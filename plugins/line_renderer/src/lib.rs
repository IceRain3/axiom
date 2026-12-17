//! A WASM provider of the Inspector's `line_renderer_section` role: Unity's
//! Line Renderer — a camera-facing ribbon through editable points.
use axiom_plugin_sdk::form::{choice, color, pair, slider, toggle, vector};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Line Renderer (WASM)";
const KIND: &str = "line_renderer";
const CONTEXT: &str = "project_session.line_renderer";
const TITLE: &str = "Line Renderer";
const ICON: &str = "line";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Эффекты";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"points": [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]], "world_space": false, "looped": false, "width": [0.1, 0.1], "color_start": [1.0, 1.0, 1.0, 1.0], "color_end": [1.0, 1.0, 1.0, 1.0], "brightness": 1.0, "blend": "alpha", "soft_edges": false})
}

const FIELDS: &[Field] = &[
    toggle("world_space", "В мире"),
    toggle("looped", "Замкнуть"),
    pair("width", "Ширина", 0.01, 0.0, 100.0),
    color("color_start", "Цвет: начало", true),
    color("color_end", "Цвет: конец", true),
    slider("brightness", "Яркость", 0.0, 8.0),
    choice("blend", "Смешивание", BLENDS),
    toggle("soft_edges", "Мягкость"),
];

const HINT: &str = "Лента через точки, всегда повёрнута к камере. Точки — в координатах объекта (двигаются вместе с ним) или, с «В мире», в координатах сцены. Ширина и цвет — в начале (X) и в конце (Y) линии. «Мягкость» размывает края. «Аддитивный» добавляет свет (лазеры, магия). Точек — до 256.";
const BLENDS: &[(&str, &str)] = &[("alpha", "Прозрачный"), ("additive", "Аддитивный")];

/// Most points of a line (the engine's limit).
const MAX_POINTS: usize = 256;

fn points(settings: &Value) -> Vec<[f64; 3]> {
    settings["points"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|point| {
            let mut xyz = [0.0; 3];
            for (index, value) in xyz.iter_mut().enumerate() {
                *value = point[index].as_f64().unwrap_or(0.0);
            }
            xyz
        })
        .collect()
}

fn top_rows(settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    let list = points(settings);
    let mut rows = vec![Ui::property(
        "Точки",
        [Ui::label(format!("{} шт.", list.len()))],
    )];
    for (index, point) in list.iter().enumerate() {
        rows.push(Ui::property(
            format!("  {}", index + 1),
            [
                Ui::vector(*point, 0.05, &format!("point:{index}/{id}")),
                Ui::button("×", &format!("point_remove:{index}/{id}"))
                    .with_hint("Удалить точку")
                    .disabled(list.len() <= 2),
            ],
        ));
    }
    rows.push(Ui::property(
        "",
        [Ui::button("+ Точка", &format!("point_add/{id}")).disabled(list.len() >= MAX_POINTS)],
    ));
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    let mut list = points(settings);
    if key == "point_add" {
        if list.len() >= MAX_POINTS {
            return Err(PluginError::invalid("a line has at most 256 points"));
        }
        // Continue the line in the direction of its last segment.
        let next = match list.as_slice() {
            [.., a, b] => [b[0] * 2.0 - a[0], b[1] * 2.0 - a[1], b[2] * 2.0 - a[2]],
            [b] => [b[0], b[1], b[2] + 1.0],
            [] => [0.0; 3],
        };
        list.push(next);
    } else if let Some(index) = key.strip_prefix("point_remove:") {
        let index: usize = index
            .parse()
            .map_err(|_| PluginError::invalid("bad point"))?;
        if list.len() <= 2 || index >= list.len() {
            return Err(PluginError::invalid("a line needs two points"));
        }
        list.remove(index);
    } else if let Some(index) = key.strip_prefix("point:") {
        let index: usize = index
            .parse()
            .map_err(|_| PluginError::invalid("bad point"))?;
        let point = list
            .get_mut(index)
            .ok_or_else(|| PluginError::invalid("bad point"))?;
        // The current point, so a one-axis edit keeps the other two.
        let mut xyz = json!({ "p": *point });
        form::apply(&mut xyz, &[vector("p", "", 0.05, -1e6, 1e6)], "p", value)?;
        for (axis, value) in point.iter_mut().enumerate() {
            *value = xyz["p"][axis].as_f64().unwrap_or(0.0);
        }
    } else {
        return form::apply(settings, FIELDS, key, value);
    }
    settings["points"] = json!(list);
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
                    edit(&mut settings, key, &event.value)?;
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
            "images": ["Textures/spot.png"], "playing": false})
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
        let mut settings = defaults();
        edit(&mut settings, "point_add", &Value::Null).unwrap();
        assert_eq!(
            settings["points"][2],
            json!([0.0, 0.0, 2.0]),
            "continues the line"
        );
        edit(&mut settings, "point:1", &json!([1.0, 2.0, 3.0])).unwrap();
        assert_eq!(settings["points"][1], json!([1.0, 2.0, 3.0]));
        edit(&mut settings, "point_remove:0", &Value::Null).unwrap();
        assert_eq!(settings["points"].as_array().unwrap().len(), 2);
        assert!(
            edit(&mut settings, "point_remove:0", &Value::Null).is_err(),
            "two points stay"
        );
        assert!(edit(&mut settings, "point:9", &json!([0, 0, 0])).is_err());
        edit(&mut settings, "point:0", &json!({"axis": 1, "value": 5.0})).unwrap();
        assert_eq!(
            points(&settings)[0],
            [1.0, 5.0, 3.0],
            "one axis from the widget"
        );
        edit(&mut settings, "blend", &json!("Аддитивный")).unwrap();
        assert_eq!(settings["blend"], "additive");
        let ui = text(&section(&context()));
        assert!(ui.contains("point:1/4") && ui.contains("point_add/4"));
        let sent = run(&[("width/4", json!([0.5, 0.0]))]);
        assert_eq!(sets(&sent).len(), 2);
    }
}
