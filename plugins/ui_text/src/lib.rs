//! A WASM provider of the Inspector's `text_section` role: Unity's Text
//! (legacy UI) — a label in the object's rectangle.
use axiom_plugin_sdk::form::{choice, color, number, toggle};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Text (WASM)";
const KIND: &str = "text";
const CONTEXT: &str = "project_session.text";
const TITLE: &str = "Text";
const ICON: &str = "ui_text";
/// Where Add Component lists it.
const MENU: &str = "Компонент/UI";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"text": "New Text", "font_size": 14.0, "color": [0.2, 0.2, 0.2, 1.0], "alignment": "upper_left", "line_spacing": 1.0, "horizontal_overflow": "wrap", "vertical_overflow": "truncate", "best_fit": false, "min_size": 10.0, "max_size": 40.0, "raycast_target": true, "rich_text": true})
}

const FIELDS: &[Field] = &[
    number("font_size", "Размер", 1.0, 1.0, 512.0).when(|settings| settings["best_fit"] != true),
    color("color", "Цвет", true),
    choice("alignment", "Выравнивание", ALIGNMENTS),
    number("line_spacing", "Интервал", 0.05, 0.1, 10.0),
    choice("horizontal_overflow", "По ширине", HORIZONTAL),
    choice("vertical_overflow", "По высоте", VERTICAL),
    toggle("best_fit", "Подгонка"),
    number("min_size", "Мин. размер", 1.0, 1.0, 512.0)
        .when(|settings| settings["best_fit"] == true),
    number("max_size", "Макс. размер", 1.0, 1.0, 512.0)
        .when(|settings| settings["best_fit"] == true),
    toggle("raycast_target", "Ловит лучи"),
    toggle("rich_text", "Разметка"),
];

const HINT: &str = "Текст в прямоугольнике объекта (шрифт — встроенный или файл .ttf, .otf из проекта; размер — в единицах холста). По ширине: «Переносить» по словам или «Выходить» за край; по высоте: «Обрезать» строки, что не влезли, или «Выходить». Подгонка — наибольший размер от Мин. до Макс., при котором текст влезает. Скрипт на этом объекте читает и меняет ctx.text, ctx.color, ctx.font_size и ctx.font (поле ввода и выпадающий список пишут в свой текст сами).";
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
const HORIZONTAL: &[(&str, &str)] = &[("wrap", "Переносить"), ("overflow", "Выходить")];
const VERTICAL: &[(&str, &str)] = &[("truncate", "Обрезать"), ("overflow", "Выходить")];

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
const NONE: &str = "— нет —";

/// "Name (id)" of a scene object from the context.
#[allow(dead_code)]
fn object_label(context: &Value, id: u64) -> String {
    let name = context["objects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|object| object["id"].as_u64() == Some(id))
        .and_then(|object| object["name"].as_str())
        .unwrap_or("?");
    format!("{name} ({id})")
}

/// A select of the scene's objects (and "none").
#[allow(dead_code)]
fn object_select(current: Option<u64>, id: u64, context: &Value, action: &str) -> Ui {
    let label = current.map_or(NONE.to_owned(), |object| object_label(context, object));
    let options = vec![NONE.to_owned()];
    Ui::select("", &label, options, action).of_objects(Some(id))
}

/// The object id of a label made by [`object_label`] (null for "none").
#[allow(dead_code)]
fn object_of(value: &Value) -> PluginResult<Value> {
    let label = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected an object"))?;
    if label == NONE {
        return Ok(Value::Null);
    }
    let id = label
        .rsplit_once(" (")
        .and_then(|(_, rest)| rest.strip_suffix(')'))
        .and_then(|id| id.parse::<u64>().ok())
        .ok_or_else(|| PluginError::invalid(format!("unknown object {label}")))?;
    Ok(json!(id))
}

/// A select of the project's images (and "none") for `key`.
#[allow(dead_code)]
fn image_row(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Ui {
    let current = settings[key]
        .as_str()
        .filter(|path| !path.is_empty())
        .unwrap_or(NONE);
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["images"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(500)
            .map(str::to_owned),
    );
    Ui::property(
        label,
        [Ui::select("", current, options, &format!("{key}/{id}"))],
    )
}

/// An image path from a select ("" for none).
#[allow(dead_code)]
fn image_of(value: &Value) -> PluginResult<Value> {
    let path = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected an image"))?;
    Ok(json!(if path == NONE { "" } else { path }))
}

/// Three axis checkboxes for a `[bool; 3]`.
#[allow(dead_code)]
fn axes_row(label: &str, key: &str, settings: &Value, id: u64) -> Ui {
    Ui::property(
        label,
        [Ui::row(["X", "Y", "Z"].iter().enumerate().map(
            |(axis, name)| {
                Ui::checkbox(
                    *name,
                    settings[key][axis].as_bool().unwrap_or(true),
                    &format!("{key}.{axis}/{id}"),
                )
            },
        ))],
    )
}

/// Set one axis of a `[bool; 3]` from "<key>.<axis>".
#[allow(dead_code)]
fn set_axis(settings: &mut Value, key: &str, value: &Value) -> PluginResult<bool> {
    let Some((field, axis)) = key.split_once('.') else {
        return Ok(false);
    };
    if !matches!(field, "axes" | "rotation_axes") {
        return Ok(false);
    }
    let axis: usize = axis
        .parse()
        .ok()
        .filter(|axis| *axis < 3)
        .ok_or_else(|| PluginError::invalid("bad axis"))?;
    let on = value
        .as_bool()
        .ok_or_else(|| PluginError::invalid("expected a boolean"))?;
    let mut axes = [true; 3];
    for (slot, item) in axes
        .iter_mut()
        .zip(settings[field].as_array().into_iter().flatten())
    {
        *slot = item.as_bool().unwrap_or(true);
    }
    axes[axis] = on;
    settings[field] = json!(axes);
    Ok(true)
}

const SELF: &str = "— этот объект —";
const MAX_CALLS: usize = 16;
const COLOR_KEYS: [&str; 5] = ["normal", "highlighted", "pressed", "selected", "disabled"];
const SELECTABLE_KEYS: [&str; 3] = ["interactable", "transition", "target_graphic"];

/// The settings as the form shows them: a control's Selectable fields
/// and its colour block at the top level (`color_<state>`).
#[allow(dead_code)]
fn view(settings: &Value) -> Value {
    let mut view = settings.clone();
    if let Some(selectable) = settings.get("selectable").and_then(Value::as_object) {
        for (key, value) in selectable {
            view[key.as_str()] = value.clone();
        }
        if let Some(map) = view.as_object_mut() {
            map.remove("selectable");
        }
    }
    let colors = view["colors"].clone();
    if colors.is_object() {
        for key in COLOR_KEYS {
            view[format!("color_{key}").as_str()] = colors[key].clone();
        }
        view["color_multiplier"] = colors["multiplier"].clone();
        if let Some(map) = view.as_object_mut() {
            map.remove("colors");
        }
    }
    view
}

/// The stored settings of an edited [`view`].
#[allow(dead_code)]
fn unview(original: &Value, view: &Value) -> Value {
    let mut out = view.clone();
    let Some(map) = out.as_object_mut() else {
        return out;
    };
    if !map.contains_key("color_normal") {
        return out;
    }
    let mut colors = json!({});
    for key in COLOR_KEYS {
        colors[key] = map.remove(&format!("color_{key}")).unwrap_or(Value::Null);
    }
    colors["multiplier"] = map.remove("color_multiplier").unwrap_or(Value::Null);
    if original.get("selectable").is_some() {
        let mut selectable = json!({ "colors": colors });
        for key in SELECTABLE_KEYS {
            selectable[key] = map.remove(key).unwrap_or(Value::Null);
        }
        map.insert("selectable".into(), selectable);
    } else {
        map.insert("colors".into(), colors);
    }
    out
}

/// An object reference row (`key` holds an object id or null).
#[allow(dead_code)]
fn object_row(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Ui {
    Ui::property(
        label,
        [object_select(
            settings[key].as_u64(),
            id,
            context,
            &format!("{key}/{id}"),
        )],
    )
}

/// Script functions taking (ctx, value) on `node`.
#[allow(dead_code)]
fn functions(context: &Value, node: u64) -> Vec<String> {
    context["functions"][node.to_string()]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(64)
        .map(str::to_owned)
        .collect()
}

/// Rows of a list of script calls (Unity's UnityEvent): an object and its
/// function per call, with add and remove.
#[allow(dead_code)]
fn call_rows(label: &str, key: &str, settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let calls = settings[key].as_array().cloned().unwrap_or_default();
    let mut rows = vec![Ui::property(
        label,
        [Ui::button("+ Вызов", &format!("{key}:add/{id}"))
            .disabled(calls.len() >= MAX_CALLS)
            .with_hint("Добавить вызов функции скрипта")],
    )];
    for (index, call) in calls.iter().enumerate() {
        let target = call["target"].as_u64();
        let function = call["function"].as_str().unwrap_or_default();
        let current = target.map_or(SELF.to_owned(), |object| object_label(context, object));
        let options = vec![SELF.to_owned()];
        rows.push(Ui::property(
            "  объект",
            [
                Ui::select("", &current, options, &format!("{key}:{index}:target/{id}"))
                    .of_objects(Some(id)),
                Ui::button("×", &format!("{key}:{index}:remove/{id}")).with_hint("Удалить вызов"),
            ],
        ));
        let mut names = functions(context, target.unwrap_or(id));
        if !function.is_empty() && !names.iter().any(|name| name == function) {
            names.insert(0, function.to_owned());
        }
        let action = format!("{key}:{index}:function/{id}");
        rows.push(Ui::property(
            "  функция",
            [if names.is_empty() {
                Ui::text_input("", function, &action)
            } else {
                Ui::select("", function, names, &action)
            }],
        ));
    }
    rows
}

/// Apply an edit of a call list: "<list>:add", "<list>:<index>:target",
/// "<list>:<index>:function" or "<list>:<index>:remove". Returns whether
/// `key` was one.
#[allow(dead_code)]
fn edit_calls(
    settings: &mut Value,
    lists: &[&str],
    key: &str,
    value: &Value,
) -> PluginResult<bool> {
    let Some((list, rest)) = key.split_once(':') else {
        return Ok(false);
    };
    if !lists.contains(&list) {
        return Ok(false);
    }
    let mut calls = settings[list].as_array().cloned().unwrap_or_default();
    if rest == "add" {
        if calls.len() >= MAX_CALLS {
            return Err(PluginError::invalid("at most 16 calls"));
        }
        calls.push(json!({"target": null, "function": ""}));
    } else {
        let (index, field) = rest
            .split_once(':')
            .ok_or_else(|| PluginError::invalid(format!("unknown field {key}")))?;
        let index: usize = index
            .parse()
            .ok()
            .filter(|index| *index < calls.len())
            .ok_or_else(|| PluginError::invalid("no such call"))?;
        match field {
            "remove" => {
                calls.remove(index);
            }
            "target" => {
                calls[index]["target"] = if value.as_str() == Some(SELF) {
                    Value::Null
                } else {
                    object_of(value)?
                };
            }
            "function" => {
                let name = value
                    .as_str()
                    .ok_or_else(|| PluginError::invalid("expected a function name"))?
                    .trim();
                if name.len() > 64 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Err(PluginError::invalid(
                        "a function name is letters, digits and _",
                    ));
                }
                calls[index]["function"] = json!(name);
            }
            _ => return Err(PluginError::invalid(format!("unknown field {key}"))),
        }
    }
    settings[list] = Value::Array(calls);
    Ok(true)
}

#[allow(unused_variables)]
fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    #[allow(unused_mut)]
    let mut rows = status_rows(context);
    let settings = &view(settings);
    rows.push(Ui::property(
        "Текст",
        [Ui::text_area(
            "",
            settings["text"].as_str().unwrap_or_default(),
            3,
            false,
            &format!("text/{id}"),
        )],
    ));
    rows.push(font_row(settings, id, &context["fonts"]));
    rows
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

#[allow(unused_variables)]
fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    #[allow(unused_mut)]
    let mut rows = Vec::new();
    let settings = &view(settings);
    rows
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    let mut view = view(settings);
    if key == "text" {
        let text = value
            .as_str()
            .ok_or_else(|| PluginError::invalid("text expects a string"))?;
        if text.len() > 16_384 {
            return Err(PluginError::invalid("the text is longer than 16384 bytes"));
        }
        view["text"] = json!(text);
        *settings = unview(settings, &view);
        return Ok(());
    }
    if key == "font" {
        view["font"] = font_of(value)?;
        *settings = unview(settings, &view);
        return Ok(());
    }
    form::apply(&mut view, FIELDS, key, value)?;
    // Best fit keeps min ≤ max.
    let (min, max) = (
        view["min_size"].as_f64().unwrap_or(10.0),
        view["max_size"].as_f64().unwrap_or(40.0),
    );
    if min > max {
        if key == "min_size" {
            view["max_size"] = json!(min);
        } else {
            view["min_size"] = json!(max);
        }
    }
    *settings = unview(settings, &view);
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
    rows.extend(form::rows(&view(settings), FIELDS, id));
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
            "driven_by": null,
            "objects": [{"id": 4, "name": "Button"}, {"id": 6, "name": "Label"}, {"id": 7, "name": "Fill"}],
            "images": ["Textures/panel.png", "Textures/icon.png"],
            "functions": {"4": ["on_click", "on_value"], "7": ["on_fill"]},
            "playing": false})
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
    fn a_font_is_chosen_from_those_of_the_project() {
        let mut ctx = context();
        ctx["fonts"] = json!(["Fonts/Title.ttf"]);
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
    fn text_and_best_fit_are_edited() {
        let mut ctx = context();
        assert!(text(&section(&ctx)).contains("New Text"));
        ctx["settings"]["best_fit"] = json!(true);
        let ui = text(&section(&ctx));
        assert!(ui.contains("min_size/4") && !ui.contains("font_size/4"));
        let sent = run(&[
            ("text/4", json!("Привет")),
            ("alignment/4", json!("По центру")),
            ("min_size/4", json!(60.0)),
        ]);
        let sets = sets(&sent);
        assert_eq!(sets[0]["text"], "Привет");
        assert_eq!(sets[2]["alignment"], "middle_center");
        assert_eq!(sets[4]["max_size"], 60.0, "pushed");
    }
}
