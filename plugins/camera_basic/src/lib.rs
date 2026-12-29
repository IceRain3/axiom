//! A WASM provider of the Inspector's `camera_section` role: field of view
//! and the main-camera flag, edited through `project_session.edit_camera`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const DEEP: &str = "Перспектива";
const FLAT: &str = "Ортографическая";

#[derive(Default)]
struct CameraSection;

impl Plugin for CameraSection {
    fn describe() -> Description {
        Description::new()
            .panel(PANEL, "Камера (WASM)")
            .menu(MenuEntry::new("Компонент/Рендеринг", "Camera", "add").icon("camera"))
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let camera = input
                    .pointer("/context/camera")
                    .filter(|camera| camera.is_object());
                let setting = |key: &str| {
                    let settings = camera.and_then(|camera| camera.get("settings"))?;
                    settings.get(key).and_then(Value::as_f64)
                };
                let number = |key: &str, usual: f64| setting(key).unwrap_or(usual);
                let flat = setting("orthographic");
                let tree = match (camera, input.pointer("/context/id").and_then(Value::as_u64)) {
                    (Some(camera), Some(id)) => Ui::component(
                        &format!("camera/{id}"),
                        "Camera",
                        "camera",
                        [MenuItem::new("Удалить компонент", &format!("remove/{id}"), false)],
                        [
                            Ui::property(
                                "Фон",
                                [Ui::select(
                                    "",
                                    if camera.pointer("/settings/clear").and_then(Value::as_str)
                                        == Some("solid_color")
                                    {
                                        "Цвет"
                                    } else {
                                        "Небо"
                                    },
                                    ["Небо".to_owned(), "Цвет".to_owned()],
                                    &format!("clear/{id}"),
                                )],
                            ),
                            Ui::property(
                                "Цвет фона",
                                [Ui::color(
                                    "",
                                    {
                                        let channel = |index: usize| {
                                            camera
                                                .pointer(&format!("/settings/background/{index}"))
                                                .and_then(Value::as_f64)
                                                .unwrap_or(0.0) as f32
                                        };
                                        [channel(0), channel(1), channel(2), 1.0]
                                    },
                                    &format!("background/{id}"),
                                )],
                            ),
                            Ui::property(
                                "Проекция",
                                [Ui::select(
                                    "",
                                    if flat.is_some() { FLAT } else { DEEP },
                                    [DEEP.to_owned(), FLAT.to_owned()],
                                    &format!("projection/{id}"),
                                )
                                .with_hint("Перспектива — далёкое меньше; ортографическая — всё в своём размере: вид сверху, изометрия, чертёж")],
                            ),
                            match flat {
                                Some(half) => Ui::property(
                                    "Размер, м",
                                    [Ui::number("", half, 0.1, &format!("orthographic/{id}"))
                                        .with_hint("Метров от середины кадра до верхнего края")],
                                ),
                                None => Ui::property(
                                    "Поле зрения",
                                    [Ui::slider(
                                        "",
                                        number("fov_degrees", 50.0),
                                        10.0,
                                        170.0,
                                        &format!("fov/{id}"),
                                    )],
                                ),
                            },
                            Ui::property(
                                "Ближняя граница, м",
                                [Ui::number("", number("near", 0.1), 0.01, &format!("near/{id}"))],
                            ),
                            Ui::property(
                                "Дальняя граница, м",
                                [Ui::number("", number("far", 2000.0), 10.0, &format!("far/{id}"))],
                            ),
                            Ui::property(
                                "Угол поверх мира",
                                [Ui::slider(
                                    "",
                                    camera
                                        .pointer("/settings/front_fov_degrees")
                                        .or(camera.pointer("/settings/fov_degrees"))
                                        .and_then(Value::as_f64)
                                        .unwrap_or(50.0),
                                    10.0,
                                    170.0,
                                    &format!("front_fov/{id}"),
                                )],
                            ),
                            Ui::property(
                                "Основная",
                                [Ui::checkbox(
                                    "",
                                    camera["main"].as_bool().unwrap_or(false),
                                    &format!("main/{id}"),
                                )],
                            ),
                            Ui::hint("«Небо» — из компонента «Небо» этого объекта или небо по умолчанию; «Цвет» — сплошной фон. Окна «Сцена» и «Игра» показывают фон основной камеры. «Угол поверх мира» — для объектов с галочкой «Поверх мира»."),
                        ],
                    ),
                    // Objects without a camera show nothing in the Inspector.
                    _ => Ui::column([]),
                };
                serde_json::to_value(tree).map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                let (field, id) = event
                    .action
                    .split_once('/')
                    .ok_or_else(|| PluginError::invalid("unknown action"))?;
                let id: u64 = id
                    .parse()
                    .map_err(|_| PluginError::invalid("bad object id"))?;
                if field == "remove" {
                    host::call("project_session.remove_camera", json!({ "id": id }))?;
                    return Ok(Value::Null);
                }
                let primary = host::call("project_session.object", json!({ "id": id }))?;
                // The field of view applies to every selected camera; only
                // one camera can be the main one.
                if field == "fov" {
                    for other in targets(&primary, id)
                        .into_iter()
                        .filter(|other| *other != id)
                    {
                        let camera = host::call("project_session.object", json!({ "id": other }))?
                            ["camera"]
                            .clone();
                        let mut settings = camera["settings"].clone();
                        settings["fov_degrees"] = event.value.clone();
                        host::call(
                            "project_session.edit_camera",
                            json!({"id": other, "settings": settings, "main": camera["main"]}),
                        )?;
                    }
                }
                let camera = primary["camera"].clone();
                if camera.is_null() {
                    return Err(PluginError::invalid("the object has no camera"));
                }
                let mut settings = camera["settings"].clone();
                let mut main = camera["main"].as_bool().unwrap_or(false);
                match field {
                    "fov" => {
                        settings["fov_degrees"] = json!(event
                            .value
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?)
                    }
                    "front_fov" => {
                        settings["front_fov_degrees"] = json!(event
                            .value
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?)
                    }
                    "near" | "far" | "orthographic" => {
                        settings[field] = json!(event
                            .value
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?)
                    }
                    "projection" => {
                        settings["orthographic"] = match event.value.as_str() {
                            Some(FLAT) => json!(5.0),
                            _ => Value::Null,
                        };
                    }
                    "clear" => {
                        settings["clear"] = json!(match event.value.as_str() {
                            Some("Небо") => "skybox",
                            Some("Цвет") => "solid_color",
                            _ => return Err(PluginError::invalid("выберите «Небо» или «Цвет»")),
                        })
                    }
                    "background" => {
                        let channels: Vec<f64> = event
                            .value
                            .as_array()
                            .filter(|items| items.len() >= 3)
                            .ok_or_else(|| PluginError::invalid("background expects channels"))?
                            [..3]
                            .iter()
                            .map(|channel| channel.as_f64().unwrap_or(0.0).clamp(0.0, 1.0))
                            .collect();
                        settings["background"] = json!(channels);
                    }
                    "main" => {
                        main = event
                            .value
                            .as_bool()
                            .ok_or_else(|| PluginError::invalid("expected true or false"))?
                    }
                    other => return Err(PluginError::invalid(format!("unknown action {other}"))),
                }
                host::call(
                    "project_session.edit_camera",
                    json!({"id": id, "settings": settings, "main": main}),
                )?;
                Ok(Value::Null)
            }
            "menu" => {
                let action = input.get("action").and_then(Value::as_str);
                if action != Some("add") {
                    return Err(PluginError::invalid("unknown menu action"));
                }
                host::call("project_session.add_camera", json!({}))?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

/// The object and, when it is part of a multi-selection, every selected
/// object (from a context's `selection`): edits apply to all of them.
fn targets(context: &Value, id: u64) -> Vec<u64> {
    let selection: Vec<u64> = context["selection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    if selection.contains(&id) {
        selection
    } else {
        vec![id]
    }
}

axiom_plugin!(CameraSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn clear_flags_background_menu_and_removal() {
        let edits = Rc::new(RefCell::new(Vec::new()));
        let log = edits.clone();
        mock::install(move |name, input| match name {
            "project_session.object" => Ok(
                json!({"id": 4, "camera": {"settings": {"fov_degrees": 50.0, "clear": "skybox", "background": [0.1, 0.2, 0.3]}, "main": true}}),
            ),
            _ => {
                log.borrow_mut().push((name.to_owned(), input));
                Ok(Value::Null)
            }
        });
        let mut plugin = CameraSection;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        plugin
            .invoke("ui_event", event("clear/4", json!("Цвет")))
            .unwrap();
        plugin
            .invoke(
                "ui_event",
                event("background/4", json!([1.0, 0.5, 2.0, 1.0])),
            )
            .unwrap();
        assert!(plugin
            .invoke("ui_event", event("clear/4", json!("?")))
            .is_err());
        plugin
            .invoke("ui_event", event("remove/4", Value::Null))
            .unwrap();
        plugin.invoke("menu", json!({"action": "add"})).unwrap();
        let edits = edits.borrow();
        assert_eq!(edits[0].1["settings"]["clear"], "solid_color");
        assert_eq!(edits[1].1["settings"]["background"], json!([1.0, 0.5, 1.0]));
        assert_eq!(edits[2].0, "project_session.remove_camera");
        assert_eq!(edits[3].0, "project_session.add_camera");
    }

    #[test]
    fn edits_field_of_view_keeping_main_flag() {
        let edits = Rc::new(RefCell::new(Vec::new()));
        let log = edits.clone();
        mock::install(move |name, input| match name {
            "project_session.object" => {
                Ok(json!({"id": 4, "camera": {"settings": {"fov_degrees": 50.0}, "main": true}}))
            }
            _ => {
                log.borrow_mut().push(input);
                Ok(Value::Null)
            }
        });
        let mut plugin = CameraSection;
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": {"id": 4, "camera": {"settings": {"fov_degrees": 50.0}, "main": true}}}))
            .unwrap();
        assert_eq!(tree["type"], "component");
        assert_eq!(tree["children"][2]["children"][0]["action"], "projection/4");
        assert_eq!(tree["children"][3]["children"][0]["action"], "fov/4");
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "fov/4", "value": 75.0}),
            )
            .unwrap();
        assert_eq!(
            edits.borrow()[0],
            json!({"id": 4, "settings": {"fov_degrees": 75.0}, "main": true})
        );
        for (action, value) in [
            ("projection/4", json!(FLAT)),
            ("near/4", json!(0.5)),
            ("projection/4", json!(DEEP)),
        ] {
            let event = json!({"panel": PANEL, "action": action, "value": value});
            plugin.invoke("ui_event", event).unwrap();
        }
        {
            let edits = edits.borrow();
            assert_eq!(edits[1]["settings"]["orthographic"], 5.0);
            assert_eq!(edits[2]["settings"]["near"], 0.5);
            assert!(edits[3]["settings"]["orthographic"].is_null());
        }
        let flat = json!({"settings": {"orthographic": 7.0}, "main": true});
        let input = json!({"panel": PANEL, "context": {"id": 4, "camera": flat}});
        let tree = plugin.invoke("ui_panel", input).unwrap();
        let size = &tree["children"][3]["children"][0];
        assert_eq!(
            (&size["action"], &size["value"]),
            (&json!("orthographic/4"), &json!(7.0))
        );
        let none = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"id": 4, "camera": null}}),
            )
            .unwrap();
        assert_eq!(none, json!({"type": "column", "children": []}));
        mock::clear();
    }
}
