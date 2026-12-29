//! A WASM provider of the Inspector's `light_section` role: the Light
//! component of Directional, Point and Spot Light objects, edited through
//! `project_session.edit_light`. The light's direction is the object's
//! rotation (it shines along local -Z), so it is changed with the gizmo.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const KINDS: [(&str, &str); 3] = [
    ("directional", "Directional"),
    ("point", "Point"),
    ("spot", "Spot"),
];

#[derive(Default)]
struct LightSection;

fn number(value: &Value, key: &str, fallback: f64) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(fallback)
}

/// Default settings of a light type (what a new light object gets).
fn defaults(kind: &str) -> Value {
    match kind {
        "point" => json!({"kind": "point", "color": [1.0, 0.92, 0.8], "intensity": 8.0,
            "range": 10.0, "spot_angle": 30.0, "shadows": false, "shadow_distance": 80.0}),
        "spot" => json!({"kind": "spot", "color": [1.0, 0.95, 0.85], "intensity": 16.0,
            "range": 15.0, "spot_angle": 40.0, "shadows": false, "shadow_distance": 80.0}),
        _ => json!({"kind": "directional", "color": [1.0, 0.96, 0.88], "intensity": 3.0,
            "range": 10.0, "spot_angle": 30.0, "shadows": true, "shadow_distance": 80.0}),
    }
}

fn section(object: &Value) -> Ui {
    let (Some(light), Some(id)) = (
        object
            .pointer("/light/settings")
            .filter(|light| light.is_object()),
        object.get("id").and_then(Value::as_u64),
    ) else {
        // Objects without a light show nothing in the Inspector.
        return Ui::column([]);
    };
    let kind = light["kind"].as_str().unwrap_or("directional");
    let label = KINDS
        .iter()
        .find(|(key, _)| *key == kind)
        .map_or("Directional", |(_, label)| label);
    let icon = format!("{kind}_light");
    let action = |field: &str| format!("{field}/{id}");
    let channel = |index: usize| {
        light["color"]
            .get(index)
            .and_then(Value::as_f64)
            .unwrap_or(1.0) as f32
    };
    let sun = kind == "directional";
    let mut rows = vec![
        Ui::property(
            "Тип",
            [Ui::select(
                "",
                label,
                KINDS.iter().map(|(_, label)| label.to_string()),
                &action("kind"),
            )],
        ),
        Ui::property(
            "Цвет",
            [Ui::color(
                "",
                [channel(0), channel(1), channel(2), 1.0],
                &action("color"),
            )],
        ),
        Ui::property(
            "Интенсивность",
            [Ui::slider(
                "",
                number(light, "intensity", 1.0),
                0.0,
                if sun { 8.0 } else { 64.0 },
                &action("intensity"),
            )],
        ),
    ];
    if !sun {
        rows.push(Ui::property(
            "Дальность",
            [Ui::slider(
                "",
                number(light, "range", 10.0),
                0.5,
                100.0,
                &action("range"),
            )],
        ));
    }
    if kind == "spot" {
        rows.push(Ui::property(
            "Угол конуса",
            [Ui::slider(
                "",
                number(light, "spot_angle", 30.0),
                4.0,
                178.0,
                &action("spot_angle"),
            )],
        ));
    }
    // Of every kind; how far they reach is a matter of the sun alone.
    rows.push(Ui::property(
        "Тени",
        [Ui::checkbox(
            "",
            light["shadows"].as_bool().unwrap_or(false),
            &action("shadows"),
        )],
    ));
    if sun {
        if light["shadows"].as_bool().unwrap_or(false) {
            rows.push(Ui::property(
                "Дальность теней",
                [Ui::slider(
                    "",
                    number(light, "shadow_distance", 80.0),
                    5.0,
                    300.0,
                    &action("shadow_distance"),
                )],
            ));
        }
    }
    if object.pointer("/light/ignored").and_then(Value::as_bool) == Some(true) {
        rows.push(Ui::hint(if sun {
            "Не светит: направленных источников больше 4, светят самые яркие."
        } else {
            "Не светит: точечных источников и прожекторов больше 4096."
        }));
    }
    rows.push(Ui::hint(match kind {
        "point" => "Светит во все стороны; жёлтые круги в сцене — дальность. Тени рисуются в шесть сторон: это дорого, включайте их у немногих ламп.",
        "spot" => "Светит конусом вдоль оси −Z объекта; поверните объект (E). Тень прожектора вшестеро дешевле, чем у точечного света.",
        _ => "Светит вдоль оси −Z объекта: поверните объект (E), чтобы сменить время суток. Тени видны вокруг камеры до «Дальности теней» в метрах; чем она меньше, тем они резче.",
    }));
    Ui::component(
        &format!("light/{id}"),
        "Light",
        &icon,
        [
            MenuItem::new("Сбросить", &action("reset"), false),
            MenuItem::new("Удалить компонент", &action("remove"), false),
        ],
        rows,
    )
}

fn apply(settings: &mut Value, field: &str, value: &Value) -> PluginResult<()> {
    let as_number = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid(format!("{field} expects a number")))
    };
    match field {
        "kind" => {
            let label = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("kind expects a name"))?;
            let (kind, _) = KINDS
                .iter()
                .find(|(_, known)| *known == label)
                .ok_or_else(|| PluginError::invalid(format!("unknown light type {label}")))?;
            if settings["kind"] != *kind {
                // Switching type keeps the colour, as in Unity.
                let color = settings["color"].clone();
                *settings = defaults(kind);
                settings["color"] = color;
            }
        }
        "color" => {
            let channels: Vec<f64> = value
                .as_array()
                .filter(|items| items.len() >= 3)
                .ok_or_else(|| PluginError::invalid("color expects channels"))?[..3]
                .iter()
                .map(|channel| channel.as_f64().unwrap_or(1.0).clamp(0.0, 1.0))
                .collect();
            settings["color"] = json!(channels);
        }
        "intensity" | "range" | "spot_angle" | "shadow_distance" => {
            settings[field] = json!(as_number()?)
        }
        "shadows" => {
            settings["shadows"] = json!(value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("shadows expects a boolean"))?)
        }
        "reset" => {
            let kind = settings["kind"]
                .as_str()
                .unwrap_or("directional")
                .to_owned();
            *settings = defaults(&kind);
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(())
}

impl Plugin for LightSection {
    fn describe() -> Description {
        Description::new()
            .panel(PANEL, "Свет (WASM)")
            .menu(MenuEntry::new("Компонент/Рендеринг", "Light", "add").icon("point_light"))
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
                let (field, id) = event
                    .action
                    .split_once('/')
                    .ok_or_else(|| PluginError::invalid("unknown action"))?;
                let id: u64 = id
                    .parse()
                    .map_err(|_| PluginError::invalid("bad object id"))?;
                let primary = host::call("project_session.object", json!({ "id": id }))?;
                for id in targets(&primary, id) {
                    if field == "remove" {
                        host::call("project_session.remove_light", json!({ "id": id }))?;
                        continue;
                    }
                    let object = host::call("project_session.object", json!({ "id": id }))?;
                    let mut settings = object
                        .pointer("/light/settings")
                        .filter(|light| light.is_object())
                        .cloned()
                        .ok_or_else(|| PluginError::invalid("the object has no light"))?;
                    apply(&mut settings, field, &event.value)?;
                    host::call(
                        "project_session.edit_light",
                        json!({"id": id, "settings": settings}),
                    )?;
                }
                Ok(Value::Null)
            }
            "menu" => {
                let action = input.get("action").and_then(Value::as_str);
                if action != Some("add") {
                    return Err(PluginError::invalid("unknown menu action"));
                }
                host::call("project_session.add_light", json!({}))?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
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

axiom_plugin!(LightSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn object(kind: &str) -> Value {
        json!({"id": 7, "light": {"settings": defaults(kind), "ignored": false}})
    }

    #[test]
    fn adds_from_the_menu_and_removes() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push(name.to_owned());
            match name {
                "project_session.object" => {
                    Ok(json!({"id": 7, "light": {"settings": defaults("point")}}))
                }
                _ => {
                    let _ = input;
                    Ok(Value::Null)
                }
            }
        });
        let mut plugin = LightSection;
        plugin.invoke("menu", json!({"action": "add"})).unwrap();
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "remove/7", "value": null}),
            )
            .unwrap();
        let calls = calls.borrow();
        assert!(calls.contains(&"project_session.add_light".to_owned()));
        assert!(calls.contains(&"project_session.remove_light".to_owned()));
        assert!(plugin.invoke("menu", json!({"action": "other"})).is_err());
    }

    #[test]
    fn renders_fields_for_each_type() {
        let sun = section(&object("directional")).to_string_lossy();
        assert!(sun.contains("shadow_distance/7"));
        assert!(sun.contains("shadows/7") && !sun.contains("range/7"));
        let spot = section(&object("spot")).to_string_lossy();
        assert!(spot.contains("range/7") && spot.contains("spot_angle/7"));
        assert!(spot.contains("shadows/7") && !spot.contains("shadow_distance/7"));
        let point = section(&object("point")).to_string_lossy();
        assert!(point.contains("range/7") && !point.contains("spot_angle/7"));
        assert_eq!(section(&json!({"id": 7, "light": null})), Ui::column([]));
        let mut ignored = object("directional");
        ignored["light"]["ignored"] = json!(true);
        assert!(section(&ignored).to_string_lossy().contains("Не светит"));
    }

    #[test]
    fn edits_go_through_edit_light() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            if name == "project_session.object" {
                return Ok(object("directional"));
            }
            log.borrow_mut().push(input);
            Ok(Value::Null)
        });
        let mut plugin = LightSection;
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        plugin
            .invoke("ui_event", event("intensity/7", json!(5.0)))
            .unwrap();
        plugin
            .invoke("ui_event", event("color/7", json!([1.0, 0.0, 0.5, 1.0])))
            .unwrap();
        plugin
            .invoke("ui_event", event("kind/7", json!("Spot")))
            .unwrap();
        assert!(plugin
            .invoke("ui_event", event("kind/7", json!("Area")))
            .is_err());
        assert!(plugin
            .invoke("ui_event", event("nope/7", json!(1)))
            .is_err());
        let sent = sent.borrow();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0]["settings"]["intensity"], 5.0);
        assert_eq!(sent[1]["settings"]["color"], json!([1.0, 0.0, 0.5]));
        assert_eq!(sent[2]["settings"]["kind"], "spot");
        assert_eq!(sent[2]["settings"]["color"], json!([1.0, 0.96, 0.88]));
        assert_eq!(sent[2]["id"], 7);
        mock::clear();
    }

    trait Lossy {
        fn to_string_lossy(&self) -> String;
    }

    impl Lossy for Ui {
        fn to_string_lossy(&self) -> String {
            serde_json::to_string(self).unwrap()
        }
    }
}
