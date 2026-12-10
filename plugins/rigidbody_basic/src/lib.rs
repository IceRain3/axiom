//! A WASM provider of the Inspector's `rigidbody_section` role: the
//! Rigidbody of the selected object (a dynamic collider). Mass, gravity
//! scale, drag and rolling are edited through `project_session.set_collider`
//! as `spec.physics`; removal keeps the collider. Trigger overlaps reach
//! scripts as `ctx.entered`, `ctx.exited`, `ctx.touching` and the optional
//! `on_enter(ctx, other)` / `on_exit(ctx, other)` functions.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";

#[derive(Default)]
struct RigidbodySection;

fn number(value: &Value, key: &str, fallback: f64) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(fallback)
}

/// Physics settings with defaults filled in.
fn physics(collider: &Value) -> Value {
    let physics = &collider["physics"];
    json!({
        "mass": number(physics, "mass", 1.0),
        "gravity_scale": number(physics, "gravity_scale", 1.0),
        "damping": number(physics, "damping", 0.0),
        "friction": number(physics, "friction", 0.6),
        "bounciness": number(physics, "bounciness", 0.0),
        "rotate": physics["rotate"].as_bool().unwrap_or(false),
        "trigger": physics["trigger"].as_bool().unwrap_or(false),
    })
}

fn section(object: &Value) -> Ui {
    let collider = &object["collider"];
    let (Some(id), true) = (
        object["id"].as_u64(),
        collider["dynamic"].as_bool().unwrap_or(false),
    ) else {
        return Ui::column([]);
    };
    let settings = physics(collider);
    let action = |field: &str| format!("{field}/{id}");
    let mut rows = vec![
        Ui::property(
            "Масса (кг)",
            [Ui::number(
                "",
                settings["mass"].as_f64().unwrap_or(1.0),
                0.05,
                &action("mass"),
            )],
        ),
        Ui::property(
            "Гравитация",
            [Ui::slider(
                "",
                settings["gravity_scale"].as_f64().unwrap_or(1.0),
                -2.0,
                4.0,
                &action("gravity_scale"),
            )],
        ),
        Ui::property(
            "Затухание",
            [Ui::slider(
                "",
                settings["damping"].as_f64().unwrap_or(0.0),
                0.0,
                10.0,
                &action("damping"),
            )],
        ),
        Ui::property(
            "Вращение",
            [Ui::checkbox(
                "катится и кувыркается",
                settings["rotate"].as_bool().unwrap_or(false),
                &action("rotate"),
            )],
        ),
    ];
    if settings["trigger"].as_bool().unwrap_or(false) {
        rows.push(Ui::hint(
            "Коллайдер — триггер: тело проходит сквозь другие и сообщает о касаниях.",
        ));
    }
    Ui::component(
        &format!("rigidbody/{id}"),
        "Rigidbody",
        "rigidbody",
        [
            MenuItem::new("Сбросить", &action("reset"), false),
            MenuItem::new("Удалить компонент", &action("remove"), false),
        ],
        rows,
    )
}

fn event(event: UiEvent) -> PluginResult<()> {
    if event.panel != PANEL {
        return Err(PluginError::invalid(format!("no panel {}", event.panel)));
    }
    let (field, id) = event
        .action
        .split_once('/')
        .ok_or_else(|| PluginError::invalid(format!("unknown action {}", event.action)))?;
    let id: u64 = id
        .parse()
        .map_err(|_| PluginError::invalid(format!("bad object id {id}")))?;
    for id in targets(id)? {
        edit(&event, field, id)?;
    }
    Ok(())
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

fn edit(event: &UiEvent, field: &str, id: u64) -> PluginResult<()> {
    if field == "remove" {
        host::call("project_session.remove_rigidbody", json!({ "id": id }))?;
        return Ok(());
    }
    let object = host::call("project_session.object", json!({ "id": id }))?;
    let mut spec = object["collider"].clone();
    if !spec["dynamic"].as_bool().unwrap_or(false) {
        return Err(PluginError::invalid("the object has no Rigidbody"));
    }
    let mut settings = physics(&spec);
    let float = || {
        event
            .value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    match field {
        "mass" => settings["mass"] = json!(float()?.clamp(0.01, 1000.0)),
        "gravity_scale" => settings["gravity_scale"] = json!(float()?.clamp(-10.0, 10.0)),
        "damping" => settings["damping"] = json!(float()?.clamp(0.0, 100.0)),
        "rotate" => {
            settings["rotate"] = json!(event
                .value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?)
        }
        "reset" => {
            settings["mass"] = json!(1.0);
            settings["gravity_scale"] = json!(1.0);
            settings["damping"] = json!(0.0);
            settings["rotate"] = json!(false);
        }
        _ => {
            return Err(PluginError::invalid(format!(
                "unknown action {}",
                event.action
            )))
        }
    }
    spec["physics"] = settings;
    host::call(
        "project_session.set_collider",
        json!({"id": id, "spec": spec}),
    )?;
    Ok(())
}

impl Plugin for RigidbodySection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Rigidbody (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let ui = input
                    .get("context")
                    .filter(|context| context.is_object())
                    .map_or_else(|| Ui::column([]), section);
                serde_json::to_value(ui).map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(RigidbodySection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn object(dynamic: bool) -> Value {
        json!({"id": 4, "collider": {"node": 4, "half_extents": [0.5, 0.5, 0.5],
            "dynamic": dynamic, "physics": {"mass": 2.0, "trigger": true}}})
    }

    #[test]
    fn shows_only_dynamic_bodies() {
        let mut plugin = RigidbodySection;
        let show = |plugin: &mut RigidbodySection, context: Value| {
            plugin
                .invoke("ui_panel", json!({"panel": PANEL, "context": context}))
                .unwrap()
        };
        assert_eq!(
            show(&mut plugin, object(false)),
            json!({"type": "column", "children": []})
        );
        assert_eq!(
            show(&mut plugin, Value::Null),
            json!({"type": "column", "children": []})
        );
        let panel = show(&mut plugin, object(true));
        assert_eq!(panel["title"], "Rigidbody");
        let text = panel.to_string();
        assert!(
            text.contains("mass/4") && text.contains("триггер"),
            "{text}"
        );
    }

    #[test]
    fn edits_keep_the_collider_and_other_settings() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.object" {
                object(true)
            } else {
                Value::Null
            })
        });
        let mut plugin = RigidbodySection;
        let send = |plugin: &mut RigidbodySection, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        send(&mut plugin, "gravity_scale/4", json!(0.0)).unwrap();
        send(&mut plugin, "mass/4", json!(-3.0)).unwrap();
        send(&mut plugin, "rotate/4", json!(true)).unwrap();
        send(&mut plugin, "remove/4", Value::Null).unwrap();
        assert!(send(&mut plugin, "fly/4", json!(1.0)).is_err());
        let calls = calls.borrow();
        let writes: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect();
        let physics = &writes[0].1["spec"]["physics"];
        assert_eq!(physics["gravity_scale"], 0.0);
        assert_eq!(physics["mass"], 2.0);
        assert_eq!(physics["trigger"], true, "collider settings are kept");
        assert_eq!(writes[1].1["spec"]["physics"]["mass"], 0.01);
        assert_eq!(writes[2].1["spec"]["physics"]["rotate"], true);
        assert_eq!(writes[0].1["spec"]["half_extents"], json!([0.5, 0.5, 0.5]));
        assert_eq!(writes[3].0, "project_session.remove_rigidbody");
        mock::clear();
    }
}
