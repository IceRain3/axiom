//! A WASM provider of the Inspector's `canvas_scaler_section` role: Unity's
//! Canvas Scaler — how canvas units become screen pixels.
use axiom_plugin_sdk::form::{choice, number, pair, slider};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Canvas Scaler (WASM)";
const KIND: &str = "canvas_scaler";
const CONTEXT: &str = "project_session.canvas_scaler";
const TITLE: &str = "Canvas Scaler";
const ICON: &str = "canvas_scaler";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Макет";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"mode": "constant_pixel_size", "scale_factor": 1.0, "reference_resolution": [800.0, 600.0], "screen_match": "match_width_or_height", "match_width_or_height": 0.0, "physical_unit": "points", "fallback_dpi": 96.0})
}

const FIELDS: &[Field] = &[
    choice("mode", "Режим", MODES),
    slider("scale_factor", "Масштаб", 0.01, 10.0)
        .when(|settings| settings["mode"] == "constant_pixel_size"),
    pair("reference_resolution", "Эталон", 1.0, 1.0, 100000.0)
        .when(|settings| settings["mode"] == "scale_with_screen_size"),
    choice("screen_match", "Подгонка", MATCHES)
        .when(|settings| settings["mode"] == "scale_with_screen_size"),
    slider("match_width_or_height", "Баланс сторон", 0.0, 1.0).when(|settings| {
        settings["mode"] == "scale_with_screen_size"
            && settings["screen_match"] == "match_width_or_height"
    }),
    choice("physical_unit", "Единицы", UNITS)
        .when(|settings| settings["mode"] == "constant_physical_size"),
    number("fallback_dpi", "DPI", 1.0, 1.0, 2000.0)
        .when(|settings| settings["mode"] == "constant_physical_size"),
];

const HINT: &str = "Сколько пикселей экрана в единице холста. «Постоянные пиксели» — единица = пиксель × Масштаб. «По размеру экрана» — интерфейс рисуется под Эталон и растягивается: «Баланс сторон» 0 — по ширине, 1 — по высоте; «Расширить» — весь холст виден, «Сжать» — заполняет экран. «Физический размер» — единицы в см, мм, дюймах или пунктах при DPI экрана (DPI берётся из поля). Нужен компонент «Холст» на этом же объекте.";
const MODES: &[(&str, &str)] = &[
    ("constant_pixel_size", "Постоянные пиксели"),
    ("scale_with_screen_size", "По размеру экрана"),
    ("constant_physical_size", "Физический размер"),
];
const MATCHES: &[(&str, &str)] = &[
    ("match_width_or_height", "Ширина или высота"),
    ("expand", "Расширить"),
    ("shrink", "Сжать"),
];
const UNITS: &[(&str, &str)] = &[
    ("centimeters", "Сантиметры"),
    ("millimeters", "Миллиметры"),
    ("inches", "Дюймы"),
    ("points", "Пункты"),
    ("picas", "Пики"),
];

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

fn top_rows(_settings: &Value, _id: u64, context: &Value) -> Vec<Ui> {
    #[allow(unused_mut)]
    let mut rows = status_rows(context);
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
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
    fn fields_follow_the_mode() {
        let mut ctx = context();
        assert!(text(&section(&ctx)).contains("scale_factor/4"));
        ctx["settings"]["mode"] = json!("scale_with_screen_size");
        let ui = text(&section(&ctx));
        assert!(ui.contains("reference_resolution/4") && ui.contains("match_width_or_height/4"));
        assert!(!ui.contains("scale_factor/4"));
        let sent = run(&[
            ("mode/4", json!("По размеру экрана")),
            (
                "reference_resolution/4",
                json!({"axis": 0, "value": 1920.0}),
            ),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["mode"], "scale_with_screen_size");
        assert_eq!(sets[2]["reference_resolution"], json!([1920.0, 600.0]));
    }
}
