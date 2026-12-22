//! A WASM provider of the Inspector's `rect_transform_section` role: Unity's
//! Rect Transform — anchors, pivot, position and size of a UI object in
//! its parent's rectangle, with anchor presets.
use axiom_plugin_sdk::form::{number, pair};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Rect Transform (WASM)";
const KIND: &str = "rect_transform";
const CONTEXT: &str = "project_session.rect_transform";
const TITLE: &str = "Rect Transform";
const ICON: &str = "rect_transform";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Макет";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"anchor_min": [0.5, 0.5], "anchor_max": [0.5, 0.5], "pivot": [0.5, 0.5], "anchored_position": [0.0, 0.0], "size_delta": [100.0, 100.0], "rotation": 0.0, "scale": [1.0, 1.0]})
}

const FIELDS: &[Field] = &[
    pair("anchored_position", "Позиция", 1.0, -100000.0, 100000.0),
    pair("size_delta", "Размер", 1.0, -100000.0, 100000.0).when(|settings| !stretched(settings)),
    pair("size_delta", "Добавка к размеру", 1.0, -100000.0, 100000.0).when(stretched),
    pair("anchor_min", "Якорь, мин.", 0.01, 0.0, 1.0),
    pair("anchor_max", "Якорь, макс.", 0.01, 0.0, 1.0),
    pair("pivot", "Опора", 0.01, -10.0, 10.0),
    number("rotation", "Поворот", 1.0, -3600.0, 3600.0),
    pair("scale", "Масштаб", 0.01, -1000.0, 1000.0),
];

const HINT: &str = "Прямоугольник UI-объекта внутри прямоугольника родителя (y вверх). Якоря — доли родителя (0…1), к которым привязаны углы объекта: одна точка — объект держит размер, раздвинутые — тянется вместе с родителем, и «Добавка к размеру» прибавляется к растянутому. Позиция — смещение опоры от якорей; Опора — точка объекта (0…1), вокруг которой поворот и масштаб. Пресет ставит якоря и опору и прижимает объект к ним. Скрипт читает итог в ctx.rect ([x, y, w, h] в пикселях экрана).";

/// Whether the object is under a Canvas, and its size laid out for the
/// reference screen.
fn status_rows(context: &Value) -> Vec<Ui> {
    if context["canvas"].is_null() {
        return vec![Ui::hint(
            "Объект не внутри холста: компонент пока не действует. Добавьте холст (Добавить объект › Интерфейс) и положите объект в него.",
        )];
    }
    let at = |value: &Value, index: usize| value[index].as_f64().unwrap_or(0.0);
    let size = &context["rect"]["size"];
    if size.is_null() {
        return Vec::new();
    }
    let screen = &context["screen"];
    vec![Ui::property(
        "Итог",
        [Ui::label(format!(
            "{:.0}x{:.0} при {:.0}x{:.0}",
            at(size, 0),
            at(size, 1),
            at(screen, 0),
            at(screen, 1)
        ))],
    )]
}

/// Anchor presets: (label, anchor_min, anchor_max). y grows upwards.
const PRESETS: &[(&str, [f64; 2], [f64; 2])] = &[
    ("По центру", [0.5, 0.5], [0.5, 0.5]),
    ("Сверху слева", [0.0, 1.0], [0.0, 1.0]),
    ("Сверху", [0.5, 1.0], [0.5, 1.0]),
    ("Сверху справа", [1.0, 1.0], [1.0, 1.0]),
    ("Слева", [0.0, 0.5], [0.0, 0.5]),
    ("Справа", [1.0, 0.5], [1.0, 0.5]),
    ("Снизу слева", [0.0, 0.0], [0.0, 0.0]),
    ("Снизу", [0.5, 0.0], [0.5, 0.0]),
    ("Снизу справа", [1.0, 0.0], [1.0, 0.0]),
    ("По ширине", [0.0, 0.5], [1.0, 0.5]),
    ("По высоте", [0.5, 0.0], [0.5, 1.0]),
    ("Растянуть", [0.0, 0.0], [1.0, 1.0]),
];
const CUSTOM: &str = "Свои";

fn pair_of(settings: &Value, key: &str) -> [f64; 2] {
    [0, 1].map(|axis| settings[key][axis].as_f64().unwrap_or(0.5))
}

/// Anchors apart on some axis: the object stretches with its parent.
fn stretched(settings: &Value) -> bool {
    let (min, max) = (
        pair_of(settings, "anchor_min"),
        pair_of(settings, "anchor_max"),
    );
    (0..2).any(|axis| min[axis] != max[axis])
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = status_rows(context);
    if let Some(group) = context["driven_by"].as_str() {
        rows.push(Ui::hint(format!(
            "Позицией и размером управляет {group} родителя (у компонента «Элемент раскладки» можно включить «Вне группы»)."
        )));
    }
    if context["canvas"]["is_self"] == true && context["canvas"]["render_mode"] != "world_space" {
        rows.push(Ui::hint(
            "Холст на весь экран: его место и размер задаёт сам холст. В режиме «В мире» здесь — размер холста.",
        ));
    }
    let (min, max) = (
        pair_of(settings, "anchor_min"),
        pair_of(settings, "anchor_max"),
    );
    let current = PRESETS
        .iter()
        .find(|(_, a, b)| *a == min && *b == max)
        .map_or(CUSTOM, |(label, ..)| *label);
    rows.push(Ui::property(
        "Якоря",
        [Ui::select(
            "",
            current,
            PRESETS
                .iter()
                .map(|(label, ..)| (*label).to_owned())
                .collect::<Vec<_>>(),
            &format!("preset/{id}"),
        )],
    ));
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "preset" {
        let label = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("preset expects a name"))?;
        let (_, min, max) = PRESETS
            .iter()
            .find(|(name, ..)| *name == label)
            .ok_or_else(|| PluginError::invalid(format!("unknown preset {label}")))?;
        // Like Unity's Shift+Alt: anchors, pivot and the rectangle snap
        // to the preset.
        settings["anchor_min"] = json!(min);
        settings["anchor_max"] = json!(max);
        let mut pivot = pair_of(settings, "pivot");
        let mut size = pair_of(settings, "size_delta");
        for axis in 0..2 {
            if min[axis] == max[axis] {
                pivot[axis] = min[axis];
            } else {
                pivot[axis] = 0.5;
                size[axis] = 0.0;
            }
        }
        settings["pivot"] = json!(pivot);
        settings["size_delta"] = json!(size);
        settings["anchored_position"] = json!([0.0, 0.0]);
        return Ok(());
    }
    form::apply(settings, FIELDS, key, value)?;
    // Anchors stay ordered: moving one pushes the other.
    let (mut min, mut max) = (
        pair_of(settings, "anchor_min"),
        pair_of(settings, "anchor_max"),
    );
    for axis in 0..2 {
        if min[axis] > max[axis] {
            if key == "anchor_min" {
                max[axis] = min[axis];
            } else {
                min[axis] = max[axis];
            }
        }
    }
    settings["anchor_min"] = json!(min);
    settings["anchor_max"] = json!(max);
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
                        call("remove_ui_component", json!({ "id": id, "kind": KIND }))?;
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
                        "set_ui_component",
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
                host::call("project_session.add_ui_component", json!({ "kind": KIND }))?;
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
            "canvas": {"id": 1, "render_mode": "screen_space_overlay", "is_self": false},
            "screen": [1920.0, 1080.0],
            "rect": {"size": [160.0, 30.0], "screen": [880.0, 525.0, 160.0, 30.0]},
            "driven_by": null, "playing": false})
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
        assert!(sent.iter().any(
            |(name, input)| name == "project_session.add_ui_component" && input["kind"] == KIND
        ));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_ui_component")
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
    fn presets_snap_and_anchors_stay_ordered() {
        let mut settings = defaults();
        edit(&mut settings, "preset", &json!("Растянуть")).unwrap();
        assert_eq!(settings["anchor_min"], json!([0.0, 0.0]));
        assert_eq!(settings["anchor_max"], json!([1.0, 1.0]));
        assert_eq!(settings["size_delta"], json!([0.0, 0.0]));
        let ui = text(&section(
            &json!({"id": 4, "settings": settings, "canvas": null}),
        ));
        assert!(
            ui.contains("Добавка к размеру")
                && ui.contains("Растянуть")
                && ui.contains("не внутри холста")
        );
        edit(&mut settings, "preset", &json!("Сверху слева")).unwrap();
        assert_eq!(settings["pivot"], json!([0.0, 1.0]));
        assert!(edit(&mut settings, "preset", &json!("Где-то")).is_err());
        edit(
            &mut settings,
            "anchor_min",
            &json!({"axis": 0, "value": 0.7}),
        )
        .unwrap();
        assert_eq!(settings["anchor_max"][0], 0.7, "pushed");
        edit(&mut settings, "anchor_max", &json!([0.2, 0.1])).unwrap();
        assert_eq!(settings["anchor_min"], json!([0.2, 0.1]), "pulled");
        let mut ctx = context();
        ctx["driven_by"] = json!("Vertical Layout Group");
        let ui = text(&section(&ctx));
        assert!(ui.contains("Vertical Layout Group") && ui.contains("160x30"));
        let sent = run(&[
            ("size_delta/4", json!({"axis": 1, "value": 40.0})),
            ("preset/4", json!("По ширине")),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["size_delta"], json!([100.0, 40.0]));
        assert_eq!(sets[2]["anchor_max"], json!([1.0, 0.5]));
    }
}
