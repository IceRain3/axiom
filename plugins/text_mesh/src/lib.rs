//! A WASM provider of the Inspector's `text_mesh_section` role: Unity's Text
//! Mesh — a text in the world, on the object's XY plane, without a Canvas.
use axiom_plugin_sdk::form::{choice, color, integer, number};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Text Mesh (WASM)";
const KIND: &str = "text_mesh";
const CONTEXT: &str = "project_session.text_mesh";
const TITLE: &str = "Text Mesh";
const ICON: &str = "ui_text";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Рендеринг";
/// Longest text, in bytes (the engine's limit).
const MAX_LENGTH: usize = 4096;

const FIELDS: &[Field] = &[
    number("size", "Размер", 0.01, 0.01, 1000.0),
    color("color", "Цвет", true),
    choice("alignment", "Опора", ALIGNMENTS),
    number("line_spacing", "Интервал", 0.05, 0.1, 10.0),
    integer("order_in_layer", "Порядок", -32767.0, 32767.0),
];

const HINT: &str = "Текст прямо в мире: таблички, имена, указатели. Холст ему не нужен. Стоит в плоскости XY объекта, без освещения, читается со стороны +Z. Размер — высота строки в метрах, «Опора» — какая точка текста в начале объекта. Строки переносятся только клавишей Enter. «Порядок» — как у спрайтов: больше — поверх, при равном ближний закрывает дальний. «Шрифт» — встроенный или файл .ttf, .otf из проекта. Скрипт на этом объекте читает и меняет ctx.text.";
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

fn text_row(settings: &Value, id: u64) -> Ui {
    Ui::property(
        "Текст",
        [Ui::text_area(
            "",
            settings["text"].as_str().unwrap_or_default(),
            3,
            false,
            &format!("text/{id}"),
        )],
    )
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    if key == "font" {
        settings["font"] = font_of(value)?;
        return Ok(());
    }
    if key != "text" {
        return form::apply(settings, FIELDS, key, value);
    }
    let text = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("text expects a string"))?;
    if text.len() > MAX_LENGTH {
        return Err(PluginError::invalid(format!(
            "the text is longer than {MAX_LENGTH} bytes"
        )));
    }
    settings["text"] = json!(text);
    Ok(())
}

const BUILT_IN_FONT: &str = "— встроенный —";

/// The select of a font file of the project.
fn font_row(settings: &Value, id: u64, fonts: &Value) -> Ui {
    let current = settings["font"].as_str().filter(|path| !path.is_empty());
    let mut options = vec![BUILT_IN_FONT.to_owned()];
    let fonts = fonts.as_array().into_iter().flatten();
    options.extend(fonts.filter_map(Value::as_str).map(str::to_owned));
    Ui::property(
        "Шрифт",
        [Ui::select(
            "",
            current.unwrap_or(BUILT_IN_FONT),
            options,
            &format!("font/{id}"),
        )],
    )
}

/// The font chosen ("": the built-in one).
fn font_of(value: &Value) -> PluginResult<Value> {
    let path = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected a font"))?;
    Ok(json!(if path == BUILT_IN_FONT { "" } else { path }))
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
    let mut rows = vec![
        text_row(settings, id),
        font_row(settings, id, &context["images"]),
    ];
    rows.extend(form::rows(settings, FIELDS, id));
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
                let primary = host::call(CONTEXT, json!({ "id": id }))?;
                for id in form::targets(&primary, id) {
                    if key == "remove" {
                        call("remove_effect", json!({ "id": id, "kind": KIND }))?;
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
                        "set_effect",
                        json!({"id": id, "kind": KIND, "settings": settings}),
                    )?;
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
                host::call("project_session.add_effect", json!({ "kind": KIND }))?;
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

    fn defaults() -> Value {
        json!({"text": "New Text", "size": 0.5, "color": [1.0, 1.0, 1.0, 1.0],
            "alignment": "middle_center", "line_spacing": 1.0, "order_in_layer": 0})
    }

    fn context() -> Value {
        json!({"id": 4, "kind": KIND, "settings": defaults(), "selection": [4, 6],
            "images": [], "playing": false})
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
        assert!(sent
            .iter()
            .any(|(name, input)| name == "project_session.add_effect" && input["kind"] == KIND));
        sent
    }

    fn sets(sent: &[(String, Value)]) -> Vec<Value> {
        sent.iter()
            .filter(|(name, _)| name == "project_session.set_effect")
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
    fn a_font_is_chosen_from_those_of_the_project() {
        let mut ctx = context();
        ctx["images"] = json!(["Fonts/Title.ttf"]);
        let ui = text(&section(&ctx));
        assert!(ui.contains("Fonts/Title.ttf") && ui.contains(BUILT_IN_FONT));
        let sent = run(&[
            ("font/4", json!("Fonts/Title.ttf")),
            ("font/4", json!(BUILT_IN_FONT)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["font"], "Fonts/Title.ttf");
        assert_eq!(sets[2]["font"], "");
    }

    #[test]
    fn texts_sizes_and_alignments_are_edited() {
        let sent = run(&[
            ("text/4", json!("Выход\nExit")),
            ("alignment/4", json!("Сверху слева")),
        ]);
        let settings = sets(&sent);
        // Every selected object with the component changes.
        assert_eq!(settings.len(), 4);
        assert_eq!(settings[0]["text"], "Выход\nExit");
        assert_eq!(settings[2]["alignment"], "upper_left");
        let mut settings = defaults();
        edit(&mut settings, "size", &json!(0.0)).unwrap();
        assert_eq!(settings["size"], 0.01);
        assert!(edit(&mut settings, "text", &json!(3)).is_err());
        assert!(edit(&mut settings, "text", &json!("я".repeat(MAX_LENGTH))).is_err());
    }
}
