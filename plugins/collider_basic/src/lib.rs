//! A WASM provider of the Inspector's `collider_section` role: add a box or
//! sphere collider, edit shape, size, trigger flag, physic material
//! (friction, bounciness) and collision layers, fit to the mesh and remove
//! with confirmation. Mass and gravity live in the Rigidbody section.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";

#[derive(Default)]
struct ColliderSection {
    /// Object whose removal waits for confirmation.
    confirm_remove: Option<u64>,
}

fn number(value: &Value, pointer: &str, default: f64) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(default)
}

/// The object and, when it is part of a multi-selection, every selected
/// object: an edit applies to all of them (one undo step).
fn targets(id: u64) -> PluginResult<Vec<u64>> {
    let object = host::call("project_session.object", json!({ "id": id }))?;
    let selection: Vec<u64> = object["selection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    Ok(if selection.contains(&id) {
        selection
    } else {
        vec![id]
    })
}

/// The spec's physics settings object, created when missing.
fn physics(spec: &mut Value) -> &mut Value {
    if !spec["physics"].is_object() {
        spec["physics"] = json!({});
    }
    &mut spec["physics"]
}

impl ColliderSection {
    fn panel(&self, object: Option<&Value>) -> Ui {
        let Some(object) = object else {
            return Ui::column([]);
        };
        let id = object["id"].as_u64().unwrap_or(0);
        let collider = &object["collider"];
        // No collider: nothing here; the Inspector's Add Component adds one.
        if collider.is_null() {
            return Ui::column([]);
        }
        let sphere = collider["shape"].as_str() == Some("sphere");
        let mut children = vec![Ui::property(
            "Форма",
            [Ui::select(
                "",
                if sphere { "sphere" } else { "box" },
                ["box".to_string(), "sphere".to_string()],
                &format!("shape/{id}"),
            )],
        )];
        if sphere {
            children.push(Ui::property(
                "Радиус",
                [Ui::number(
                    "",
                    number(collider, "/half_extents/0", 0.5),
                    0.01,
                    &format!("radius/{id}"),
                )],
            ));
        } else {
            children.push(Ui::property(
                "Размер",
                [Ui::vector(
                    (0..3)
                        .map(|axis| number(collider, &format!("/half_extents/{axis}"), 0.5) * 2.0),
                    0.01,
                    &format!("size/{id}"),
                )],
            ));
        }
        children.push(Ui::property(
            "Триггер",
            [Ui::checkbox(
                "",
                collider["physics"]["trigger"].as_bool().unwrap_or(false),
                &format!("trigger/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Трение",
            [Ui::slider(
                "",
                number(collider, "/physics/friction", 0.6),
                0.0,
                1.0,
                &format!("friction/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Упругость",
            [Ui::slider(
                "",
                number(collider, "/physics/bounciness", 0.0),
                0.0,
                1.0,
                &format!("bounciness/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Слой",
            [Ui::number(
                "",
                number(collider, "/collision/layers", 1.0),
                1.0,
                &format!("layers/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Маска",
            [Ui::number(
                "",
                number(collider, "/collision/mask", u32::MAX as f64),
                1.0,
                &format!("mask/{id}"),
            )],
        ));
        Ui::component(
            &format!("collider/{id}"),
            if sphere {
                "Sphere Collider"
            } else {
                "Box Collider"
            },
            "collider",
            [
                MenuItem::new("Подогнать под меш", &format!("fit/{id}"), false),
                MenuItem::new("Удалить компонент", &format!("confirm_remove/{id}"), false),
            ],
            children,
        )
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let parts: Vec<&str> = event.action.split('/').collect();
        let id = |text: &str| -> PluginResult<u64> {
            text.parse()
                .map_err(|_| PluginError::invalid(format!("bad object id {text}")))
        };
        let float = || {
            event
                .value
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| PluginError::invalid("expected a number"))
        };
        match parts.as_slice() {
            ["add", object, shape] => {
                host::call(
                    "project_session.add_collider",
                    json!({"id": id(object)?, "shape": shape}),
                )?;
            }
            ["fit", object] => {
                for object in targets(id(object)?)? {
                    host::call("project_session.fit_collider", json!({ "id": object }))?;
                }
            }
            ["remove", object] => self.confirm_remove = Some(id(object)?),
            ["cancel_remove"] => self.confirm_remove = None,
            ["confirm_remove", object] => {
                self.confirm_remove = None;
                for object in targets(id(object)?)? {
                    let current = host::call("project_session.object", json!({ "id": object }))?;
                    host::call(
                        "project_session.remove_collider",
                        json!({"id": object, "generation": current["generation"], "revision": current["revision"]}),
                    )?;
                }
            }
            [field, object, rest @ ..] => {
                for object in targets(id(object)?)? {
                    let current = host::call("project_session.object", json!({ "id": object }))?;
                    let mut spec = current["collider"].clone();
                    if spec.is_null() {
                        return Err(PluginError::invalid("the object has no collider"));
                    }
                    if spec["collision"].is_null() {
                        spec["collision"] = json!({"layers": 1, "mask": u32::MAX});
                    }
                    match (*field, rest) {
                        ("shape", []) => {
                            let shape = event
                                .value
                                .as_str()
                                .filter(|shape| matches!(*shape, "box" | "sphere"))
                                .ok_or_else(|| PluginError::invalid("shape is box or sphere"))?;
                            spec["shape"] = json!(shape);
                            if shape == "sphere" {
                                let radius = number(&spec, "/half_extents/0", 0.5);
                                spec["half_extents"] = json!([radius, radius, radius]);
                            }
                        }
                        ("size", []) => {
                            let axis = event.value["axis"]
                                .as_u64()
                                .filter(|axis| *axis < 3)
                                .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?
                                as usize;
                            let size = event.value["value"]
                                .as_f64()
                                .filter(|value| value.is_finite())
                                .ok_or_else(|| PluginError::invalid("expected a number"))?;
                            spec["half_extents"][axis] = json!((size / 2.0).max(0.005));
                        }
                        ("size", [axis]) => {
                            let axis: usize =
                                axis.parse().ok().filter(|axis| *axis < 3).ok_or_else(|| {
                                    PluginError::invalid("axis must be 0, 1 or 2")
                                })?;
                            spec["half_extents"][axis] = json!((float()? / 2.0).max(0.005));
                        }
                        ("radius", []) => {
                            let radius = float()?.max(0.005);
                            spec["half_extents"] = json!([radius, radius, radius]);
                        }
                        ("dynamic", []) => {
                            spec["dynamic"] = json!(event
                                .value
                                .as_bool()
                                .ok_or_else(|| PluginError::invalid("expected true or false"))?);
                        }
                        ("trigger", []) => {
                            let trigger = event
                                .value
                                .as_bool()
                                .ok_or_else(|| PluginError::invalid("expected true or false"))?;
                            physics(&mut spec)["trigger"] = json!(trigger);
                        }
                        (material @ ("friction" | "bounciness"), []) => {
                            physics(&mut spec)[material] = json!(float()?.clamp(0.0, 1.0));
                        }
                        (layer @ ("layers" | "mask"), []) => {
                            let value = float()?.round().clamp(0.0, u32::MAX as f64) as u32;
                            spec["collision"][layer] = json!(value);
                        }
                        _ => {
                            return Err(PluginError::invalid(format!(
                                "unknown action {}",
                                event.action
                            )))
                        }
                    }
                    host::call(
                        "project_session.set_collider",
                        json!({"id": object, "spec": spec}),
                    )?;
                }
            }
            _ => {
                return Err(PluginError::invalid(format!(
                    "unknown action {}",
                    event.action
                )))
            }
        }
        Ok(())
    }
}

impl Plugin for ColliderSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Коллайдер (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let object = input.get("context").filter(|context| context.is_object());
                serde_json::to_value(self.panel(object))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(ColliderSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn object() -> Value {
        json!({"id": 3, "generation": 1, "revision": 7, "collider": {"node": 3, "half_extents": [0.5, 1.0, 0.5], "dynamic": false}, "collider_add_blocked": null})
    }

    #[test]
    fn edits_size_layers_and_confirms_removal() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.object" {
                object()
            } else {
                Value::Null
            })
        });
        let mut plugin = ColliderSection::default();
        let send = |plugin: &mut ColliderSection, action: &str, value: Value| {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap()
        };
        send(&mut plugin, "size/3/1", json!(4.0));
        send(&mut plugin, "layers/3", json!(5.0));
        send(&mut plugin, "trigger/3", json!(true));
        send(&mut plugin, "bounciness/3", json!(1.5));
        send(&mut plugin, "remove/3", Value::Null);
        let panel = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": object()}))
            .unwrap();
        assert!(panel.to_string().contains("confirm_remove/3"));
        send(&mut plugin, "confirm_remove/3", Value::Null);
        let calls = calls.borrow();
        let writes: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect();
        assert_eq!(writes[0].1["spec"]["half_extents"], json!([0.5, 2.0, 0.5]));
        assert_eq!(
            writes[1].1["spec"]["collision"],
            json!({"layers": 5, "mask": u32::MAX})
        );
        assert_eq!(writes[2].1["spec"]["physics"], json!({"trigger": true}));
        assert_eq!(writes[3].1["spec"]["physics"], json!({"bounciness": 1.0}));
        assert_eq!(writes[4].0, "project_session.remove_collider");
        assert_eq!(writes[4].1["revision"], 7);
        mock::clear();
    }

    #[test]
    fn shows_nothing_without_a_collider() {
        let plugin = ColliderSection::default();
        let none = json!({"id": 3, "collider": null, "collider_add_blocked": null});
        assert_eq!(
            serde_json::to_value(plugin.panel(Some(&none))).unwrap(),
            json!({"type": "column", "children": []})
        );
        let panel = serde_json::to_value(plugin.panel(Some(&object()))).unwrap();
        assert_eq!(panel["type"], "component");
        assert_eq!(panel["title"], "Box Collider");
        assert!(panel.to_string().contains("confirm_remove/3"));
    }
}
