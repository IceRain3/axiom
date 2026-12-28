//! A WASM provider of the Inspector's `capsule_collider_section` role: Unity's Capsule Collider
//! on the selected object — a capsule with its center, radius, height and direction (X, Y or Z). Trigger, physic
//! material (friction, bounciness) and collision layers are shared by every
//! collider; mass and gravity live in the Rigidbody section. An
//! object may have several colliders: they are parts of one body.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const SHAPE: &str = "capsule";
const TITLE: &str = "Capsule Collider";
const MENU: &str = "Компонент/Физика";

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
/// object: an edit applies to all of them (one undo step each).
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

/// The spec's collider settings (center, direction, convex), created when
/// missing.
fn extra(spec: &mut Value) -> &mut Value {
    if !spec["collider"].is_object() {
        spec["collider"] = json!({});
    }
    &mut spec["collider"]
}

fn axis_edit(value: &Value, axis: Option<&str>) -> PluginResult<(usize, f64)> {
    let (axis, number) = match axis {
        Some(axis) => (axis.parse::<usize>().ok(), value.as_f64()),
        None => (
            value["axis"].as_u64().map(|axis| axis as usize),
            value["value"].as_f64(),
        ),
    };
    let axis = axis
        .filter(|axis| *axis < 3)
        .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?;
    let number = number
        .filter(|value| value.is_finite())
        .ok_or_else(|| PluginError::invalid("expected a number"))?;
    Ok((axis, number))
}

const DIRECTIONS: [(&str, &str); 3] = [("x", "Ось X"), ("y", "Ось Y"), ("z", "Ось Z")];

/// How friction and bounciness of two colliders become one; of two ways the
/// later one here counts.
const COMBINE: [(&str, &str); 5] = [
    ("old", "Как раньше"),
    ("average", "Среднее"),
    ("minimum", "Меньшее"),
    ("multiply", "Произведение"),
    ("maximum", "Большее"),
];

fn combine(title: &str, value: &Value, action: &str) -> Ui {
    let now = value.as_str().unwrap_or("old");
    let label = COMBINE.iter().find(|(key, _)| *key == now);
    let options = COMBINE.iter().map(|(_, text)| (*text).to_owned());
    let hint = "Если у двух коллайдеров выбрано разное, действует то, что ниже в списке.";
    let choice = Ui::select("", label.map_or(now, |(_, text)| *text), options, action);
    Ui::property(title, [choice.with_hint(hint)])
}

fn combine_key(value: &Value) -> PluginResult<&'static str> {
    let label = value.as_str().unwrap_or_default();
    let mut all = COMBINE.iter();
    all.find(|(key, text)| *key == label || *text == label)
        .map(|(key, _)| *key)
        .ok_or_else(|| PluginError::invalid("unknown way to combine"))
}

impl ColliderSection {
    fn panel(&self, object: Option<&Value>) -> Ui {
        let Some(object) = object else {
            return Ui::column([]);
        };
        let id = object["id"].as_u64().unwrap_or(0);
        let collider = &object["collider"];
        // Without this kind of collider: nothing here.
        if collider.is_null() || collider["shape"].as_str().unwrap_or("box") != SHAPE {
            return Ui::column([]);
        }
        let center: Vec<f64> = (0..3)
            .map(|axis| number(collider, &format!("/collider/center/{axis}"), 0.0))
            .collect();
        let mut children = Vec::new();
        if self.confirm_remove == Some(id) {
            children.push(Ui::row([
                Ui::label("Удалить коллайдер?"),
                Ui::button("Удалить", &format!("confirm_remove/{id}")),
                Ui::button("Отмена", "cancel_remove"),
            ]));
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
            "Центр",
            [Ui::vector(
                (0..3).map(|axis| number(collider, &format!("/collider/center/{axis}"), 0.0)),
                0.01,
                &format!("center/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Радиус",
            [Ui::number(
                "",
                number(collider, "/half_extents/0", 0.5),
                0.01,
                &format!("radius/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Высота",
            [Ui::number(
                "",
                number(collider, "/half_extents/1", 1.0) * 2.0,
                0.01,
                &format!("height/{id}"),
            )],
        ));
        let direction = collider["collider"]["direction"].as_str().unwrap_or("y");
        let label = DIRECTIONS
            .iter()
            .find(|(key, _)| *key == direction)
            .map_or("Ось Y", |(_, text)| *text);
        children.push(Ui::property(
            "Направление",
            [Ui::select(
                "",
                label,
                DIRECTIONS
                    .iter()
                    .map(|(_, text)| text.to_string())
                    .collect::<Vec<_>>(),
                &format!("direction/{id}"),
            )],
        ));
        children.push(Ui::property(
            "Трение",
            [Ui::number(
                "",
                number(collider, "/physics/friction", 0.6),
                0.01,
                &format!("friction/{id}"),
            )],
        ));
        children.push(combine(
            "Смешивание трения",
            &collider["physics"]["friction_combine"],
            &format!("friction_combine/{id}"),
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
        children.push(combine(
            "Смешивание упругости",
            &collider["physics"]["bounce_combine"],
            &format!("bounce_combine/{id}"),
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
        children.push(Ui::hint("Капсула (цилиндр со сферами на концах): Радиус, полная Высота и Направление оси. Подходит для персонажей и столбов; повёрнута вместе с объектом, а с компонентом «Физическое тело» без «Вращения» сама не падает."));
        let _ = &center;
        let mut menu = Vec::new();
        if true {
            menu.push(MenuItem::new(
                "Подогнать под меш",
                &format!("fit/{id}"),
                false,
            ));
        }
        menu.push(MenuItem::new(
            "Удалить компонент",
            &format!("remove/{id}"),
            false,
        ));
        Ui::component(
            &format!("collider/{id}"),
            TITLE,
            "capsule_collider",
            menu,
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
            ["add", object] => {
                host::call(
                    "project_session.add_collider",
                    json!({"id": id(object)?, "shape": SHAPE}),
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
                        ("size", rest) => {
                            let (axis, size) = axis_edit(&event.value, rest.first().copied())?;
                            spec["half_extents"][axis] = json!((size / 2.0).clamp(0.005, 500.0));
                        }
                        ("center", rest) => {
                            let (axis, value) = axis_edit(&event.value, rest.first().copied())?;
                            if !extra(&mut spec)["center"].is_array() {
                                extra(&mut spec)["center"] = json!([0.0, 0.0, 0.0]);
                            }
                            extra(&mut spec)["center"][axis] =
                                json!(value.clamp(-10000.0, 10000.0));
                        }
                        ("radius", []) => {
                            let radius = float()?.clamp(0.005, 500.0);
                            if SHAPE == "capsule" {
                                let half = number(&spec, "/half_extents/1", 1.0).max(radius);
                                spec["half_extents"] = json!([radius, half, radius]);
                            } else {
                                spec["half_extents"] = json!([radius, radius, radius]);
                            }
                        }
                        ("height", []) => {
                            let radius = number(&spec, "/half_extents/0", 0.5);
                            let half = (float()? / 2.0).clamp(radius, 500.0);
                            spec["half_extents"][1] = json!(half);
                        }
                        ("direction", []) => {
                            let label = event
                                .value
                                .as_str()
                                .ok_or_else(|| PluginError::invalid("expected an axis"))?;
                            let direction = DIRECTIONS
                                .iter()
                                .find(|(key, text)| *key == label || *text == label)
                                .map(|(key, _)| *key)
                                .ok_or_else(|| PluginError::invalid("direction is x, y or z"))?;
                            extra(&mut spec)["direction"] = json!(direction);
                        }
                        ("convex", []) => {
                            extra(&mut spec)["convex"] = json!(event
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
                        ("friction", []) => {
                            physics(&mut spec)["friction"] = json!(float()?.clamp(0.0, 100.0));
                        }
                        ("bounciness", []) => {
                            physics(&mut spec)["bounciness"] = json!(float()?.clamp(0.0, 1.0));
                        }
                        (material @ ("friction_combine" | "bounce_combine"), []) => {
                            physics(&mut spec)[material] = json!(combine_key(&event.value)?);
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
        Description::new()
            .panel(PANEL, "Capsule Collider (WASM)")
            .menu(MenuEntry::new(MENU, TITLE, "add").icon("capsule_collider"))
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
            "menu" => {
                let action = input
                    .get("action")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PluginError::invalid("menu expects an action"))?;
                if action != "add" {
                    return Err(PluginError::invalid(format!("unknown action {action}")));
                }
                host::call("project_session.add_collider", json!({ "shape": SHAPE }))?;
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
        json!({"id": 3, "generation": 1, "revision": 7, "selection": [3],
            "collider": {"node": 3, "shape": SHAPE, "half_extents": [0.5, 1.0, 0.5], "dynamic": false},
            "collider_add_blocked": null})
    }

    fn run(actions: &[(&str, Value)]) -> Vec<(String, Value)> {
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
        for (action, value) in actions {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap();
        }
        plugin.invoke("menu", json!({"action": "add"})).unwrap();
        mock::clear();
        let calls = calls.borrow().clone();
        calls
            .into_iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect()
    }

    #[test]
    fn edits_material_layers_and_removes_after_confirmation() {
        let writes = run(&[
            ("friction/3", json!(2.0)),
            ("friction_combine/3", json!("Большее")),
            ("bounce_combine/3", json!("average")),
        ]);
        assert_eq!(writes[0].1["spec"]["physics"], json!({"friction": 2.0}));
        assert_eq!(
            writes[1].1["spec"]["physics"],
            json!({"friction_combine": "maximum"})
        );
        assert_eq!(
            writes[2].1["spec"]["physics"],
            json!({"bounce_combine": "average"})
        );
        let writes = run(&[
            ("layers/3", json!(5.0)),
            ("trigger/3", json!(true)),
            ("bounciness/3", json!(1.5)),
            ("center/3", json!({"axis": 1, "value": 0.25})),
            ("remove/3", Value::Null),
            ("confirm_remove/3", Value::Null),
        ]);
        assert_eq!(
            writes[0].1["spec"]["collision"],
            json!({"layers": 5, "mask": u32::MAX})
        );
        assert_eq!(writes[1].1["spec"]["physics"], json!({"trigger": true}));
        assert_eq!(writes[2].1["spec"]["physics"], json!({"bounciness": 1.0}));
        assert_eq!(
            writes[3].1["spec"]["collider"]["center"],
            json!([0.0, 0.25, 0.0])
        );
        assert_eq!(writes[4].0, "project_session.remove_collider");
        assert_eq!(writes[4].1["revision"], 7);
        assert_eq!(writes[5].0, "project_session.add_collider");
        assert_eq!(writes[5].1["shape"], SHAPE);
    }

    #[test]
    fn shows_only_its_own_shape() {
        let plugin = ColliderSection::default();
        let none = json!({"id": 3, "collider": null, "collider_add_blocked": null});
        assert_eq!(
            serde_json::to_value(plugin.panel(Some(&none))).unwrap(),
            json!({"type": "column", "children": []})
        );
        let other = json!({"id": 3, "collider": {"shape": "box", "half_extents": [1.0, 1.0, 1.0]}});
        assert_eq!(
            serde_json::to_value(plugin.panel(Some(&other))).unwrap(),
            json!({"type": "column", "children": []})
        );
        let panel = serde_json::to_value(plugin.panel(Some(&object()))).unwrap();
        assert_eq!(panel["type"], "component");
        assert_eq!(panel["title"], TITLE);
        assert!(panel.to_string().contains("remove/3"));
        let writes = run(&[
            ("height/3", json!(3.0)),
            ("direction/3", json!("Ось X")),
            ("radius/3", json!(0.25)),
        ]);
        assert_eq!(writes[0].1["spec"]["half_extents"][1], 1.5);
        assert_eq!(writes[1].1["spec"]["collider"]["direction"], "x");
        assert_eq!(
            writes[2].1["spec"]["half_extents"],
            json!([0.25, 1.0, 0.25])
        );
        assert!(panel.to_string().contains("Направление"));
    }
}
