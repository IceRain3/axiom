//! A WASM provider of the Inspector's `canvas_section` role: Unity's Canvas —
//! the root of a UI: over the screen or a plane in the world.
use axiom_plugin_sdk::form::{choice, integer, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Canvas (WASM)";
const KIND: &str = "canvas";
const CONTEXT: &str = "project_session.canvas";
const TITLE: &str = "Canvas";
const ICON: &str = "canvas";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Макет";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"render_mode": "screen_space_overlay", "sort_order": 0, "pixel_perfect": false})
}

const FIELDS: &[Field] = &[
    choice("render_mode", "Режим", MODES),
    integer("sort_order", "Порядок", -32768.0, 32767.0),
    toggle("pixel_perfect", "Пиксели"),
];

const HINT: &str = "Корень интерфейса: дети с компонентом «Прямоугольник интерфейса» раскладываются в его прямоугольнике. «Поверх экрана» — весь экран игры (контуры видны в окне «Игра»). Порядок — какой холст выше при перекрытии и при нажатиях. Пиксели — округлять края до пикселей. Нажатия ловит компонент «Лучи по видимым объектам» на холсте. Картинки, текст и кнопки — в группе «Интерфейс»; холст рисуется в окне «Игра» и в игре.";
const MODES: &[(&str, &str)] = &[
    ("screen_space_overlay", "Поверх экрана"),
    ("screen_space_camera", "Экран (камера)"),
    ("world_space", "В мире"),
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
    match context["settings"]["render_mode"].as_str() {
        Some("world_space") => rows.push(Ui::hint(
            "В мире: холст — плоскость объекта (ось +Z от камеры), размер в единицах задаёт компонент «Прямоугольник интерфейса»; уменьшите сам объект (например 0.01).",
        )),
        Some("screen_space_camera") => rows.push(Ui::hint(
            "Экран (камера) пока раскладывается как «Поверх экрана».",
        )),
        _ => {}
    }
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
    fn modes_are_explained_and_edited() {
        let mut ctx = context();
        ctx["settings"]["render_mode"] = json!("world_space");
        assert!(text(&section(&ctx)).contains("В мире: холст"));
        let sent = run(&[
            ("render_mode/4", json!("Экран (камера)")),
            ("sort_order/4", json!(40000)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["render_mode"], "screen_space_camera");
        assert_eq!(sets[2]["sort_order"], 32767);
    }
}
