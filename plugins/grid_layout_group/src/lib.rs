//! A WASM provider of the Inspector's `grid_layout_group_section` role:
//! Unity's Grid Layout Group — lays the children out in a grid of equal cells.
use axiom_plugin_sdk::form::{choice, integer, pair, vector4};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Grid Layout Group (WASM)";
const KIND: &str = "grid_layout_group";
const CONTEXT: &str = "project_session.grid_layout_group";
const TITLE: &str = "Grid Layout Group";
const ICON: &str = "grid_layout";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Макет";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"padding": [0.0, 0.0, 0.0, 0.0], "cell_size": [100.0, 100.0], "spacing": [0.0, 0.0], "start_corner": "upper_left", "start_axis": "horizontal", "child_alignment": "upper_left", "constraint": "flexible", "constraint_count": 2})
}

const FIELDS: &[Field] = &[
    vector4(
        "padding",
        "Отступы",
        ["Л", "П", "В", "Н"],
        1.0,
        -10000.0,
        10000.0,
    ),
    pair("cell_size", "Ячейка", 1.0, 0.0, 100000.0),
    pair("spacing", "Интервал", 1.0, -10000.0, 10000.0),
    choice("start_corner", "Начало", CORNERS),
    choice("start_axis", "Порядок", AXES),
    choice("child_alignment", "Выравнивание", ALIGNMENTS),
    choice("constraint", "Сетка", CONSTRAINTS),
    integer("constraint_count", "Число", 1.0, 1000.0)
        .when(|settings| settings["constraint"] != "flexible"),
];

const HINT: &str = "Ставит детей с компонентом «Прямоугольник интерфейса» в сетку одинаковых ячеек размера «Ячейка». Начало — угол первой ячейки; Порядок — заполнять строки или столбцы. Сетка «Гибко» — сколько влезет в ширину; «Столбцов» / «Строк» — ровно Число. Выравнивание — где сетка, если она меньше прямоугольника объекта.";
const CORNERS: &[(&str, &str)] = &[
    ("upper_left", "Сверху слева"),
    ("upper_right", "Сверху справа"),
    ("lower_left", "Снизу слева"),
    ("lower_right", "Снизу справа"),
];
const AXES: &[(&str, &str)] = &[("horizontal", "По строкам"), ("vertical", "По столбцам")];
const CONSTRAINTS: &[(&str, &str)] = &[
    ("flexible", "Гибко"),
    ("fixed_column_count", "Столбцов"),
    ("fixed_row_count", "Строк"),
];
const ALIGNMENTS: &[(&str, &str)] = &[
    ("upper_left", "Сверху слева"),
    ("upper_center", "Сверху по центру"),
    ("upper_right", "Сверху справа"),
    ("middle_left", "Слева"),
    ("middle_center", "По центру"),
    ("middle_right", "Справа"),
    ("lower_left", "Снизу слева"),
    ("lower_center", "Снизу по центру"),
    ("lower_right", "Снизу справа"),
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
    fn the_count_follows_the_constraint() {
        let mut ctx = context();
        assert!(!text(&section(&ctx)).contains("constraint_count/4"));
        ctx["settings"]["constraint"] = json!("fixed_column_count");
        assert!(text(&section(&ctx)).contains("constraint_count/4"));
        let sent = run(&[
            ("constraint/4", json!("Строк")),
            ("cell_size/4", json!({"axis": 0, "value": 64.0})),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["constraint"], "fixed_row_count");
        assert_eq!(sets[2]["cell_size"], json!([64.0, 100.0]));
    }
}
