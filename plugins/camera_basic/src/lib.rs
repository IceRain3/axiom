//! A WASM provider of the Inspector's `camera_section` role: field of view
//! and the main-camera flag, edited through `project_session.edit_camera`.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";

#[derive(Default)]
struct CameraSection;

impl Plugin for CameraSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Камера (WASM)")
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
                let tree = match (camera, input.pointer("/context/id").and_then(Value::as_u64)) {
                    (Some(camera), Some(id)) => Ui::component(
                        &format!("camera/{id}"),
                        "Camera",
                        "camera",
                        [],
                        [
                            Ui::property(
                                "Поле зрения",
                                [Ui::slider(
                                    "",
                                    camera
                                        .pointer("/settings/fov_degrees")
                                        .and_then(Value::as_f64)
                                        .unwrap_or(50.0),
                                    10.0,
                                    170.0,
                                    &format!("fov/{id}"),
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
        assert_eq!(tree["children"][0]["children"][0]["action"], "fov/4");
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
