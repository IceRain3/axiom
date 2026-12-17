//! A WASM provider of the Inspector's `projector_section` role: Unity's
//! Projector — casts a spot, a square or an image onto the surfaces in its
//! frustum (blob shadows, light spots, decals).
use axiom_plugin_sdk::form::{choice, color, number, slider};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Projector (WASM)";
const KIND: &str = "projector";
const CONTEXT: &str = "project_session.projector";
const TITLE: &str = "Projector";
const ICON: &str = "projector";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Эффекты";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"orthographic": false, "fov": 30.0, "size": 1.0, "aspect": 1.0, "near": 0.1, "far": 10.0, "color": [0.0, 0.0, 0.0, 0.6], "brightness": 1.0, "blend": "multiply", "shape": "disc", "texture": "", "falloff": 0.3})
}

const FIELDS: &[Field] = &[
    slider("fov", "Угол, °", 1.0, 179.0).when(|settings| settings["orthographic"] != true),
    number("size", "Размер, м", 0.05, 0.01, 1000.0)
        .when(|settings| settings["orthographic"] == true),
    number("aspect", "Пропорция", 0.05, 0.05, 20.0),
    number("near", "Ближняя, м", 0.05, 0.01, 1000.0),
    number("far", "Дальняя, м", 0.1, 0.02, 10000.0),
    choice("blend", "Режим", PROJECTOR_BLENDS),
    choice("shape", "Форма", SHAPES),
    color("color", "Цвет", true),
    slider("brightness", "Яркость", 0.0, 8.0).when(|settings| settings["blend"] == "additive"),
    slider("falloff", "Затухание", 0.0, 1.0),
];

const HINT: &str = "Проецирует пятно, квадрат или картинку на поверхности внутри своей пирамиды вдоль оси −Z объекта (как камера). «Затемнение» — тени-пятна под персонажами, «Свет» — световые пятна, «Наклейка» — рисунок поверх поверхности (декали). Альфа цвета — сила. Выбор картинки (PNG/JPEG проекта) включает форму «Картинка»; её прозрачность — маска. Пирамида видна, когда объект выбран.";

const PROJECTOR_BLENDS: &[(&str, &str)] = &[
    ("multiply", "Затемнение"),
    ("additive", "Свет"),
    ("alpha", "Наклейка"),
];
const SHAPES: &[(&str, &str)] = &[
    ("disc", "Круг"),
    ("square", "Квадрат"),
    ("texture", "Картинка"),
];
const NO_IMAGE: &str = "— картинка —";
const PROJECTIONS: [&str; 2] = ["Перспектива", "Параллельная"];

/// Perspective or orthographic (stored as `orthographic`).
fn top_rows(settings: &Value, id: u64, _context: &Value) -> Vec<Ui> {
    let current = PROJECTIONS[usize::from(settings["orthographic"] == true)];
    vec![Ui::property(
        "Проекция",
        [Ui::select(
            "",
            current,
            PROJECTIONS.map(str::to_owned).to_vec(),
            &format!("projection/{id}"),
        )],
    )]
}

/// The image choice of a textured projector (from the project's images).
fn bottom_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let current = settings["texture"].as_str().unwrap_or_default();
    let images: Vec<String> = std::iter::once(NO_IMAGE.to_owned())
        .chain(
            context["images"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        )
        .collect();
    vec![Ui::property(
        "Картинка",
        [Ui::select(
            "",
            if current.is_empty() {
                NO_IMAGE
            } else {
                current
            },
            images,
            &format!("texture/{id}"),
        )],
    )]
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    match key {
        "projection" => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("projection expects a name"))?;
            let index = PROJECTIONS
                .iter()
                .position(|known| *known == name)
                .ok_or_else(|| PluginError::invalid(format!("unknown projection {name}")))?;
            settings["orthographic"] = json!(index == 1);
        }
        // Choosing an image projects it; no image falls back to a disc.
        "texture" => {
            let path = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("texture expects a path"))?;
            if path == NO_IMAGE {
                settings["texture"] = json!("");
                if settings["shape"] == "texture" {
                    settings["shape"] = json!("disc");
                }
            } else {
                settings["texture"] = json!(path);
                settings["shape"] = json!("texture");
            }
        }
        _ => {
            form::apply(settings, FIELDS, key, value)?;
            if settings["shape"] == "texture"
                && settings["texture"].as_str().unwrap_or_default().is_empty()
            {
                return Err(PluginError::invalid("choose a picture first (Картинка)"));
            }
        }
    }
    // Near stays in front of far.
    let near = settings["near"].as_f64().unwrap_or(0.1);
    let far = settings["far"].as_f64().unwrap_or(10.0);
    if far <= near {
        if key == "far" {
            settings["near"] = json!((far * 0.5).max(0.01));
        } else {
            settings["far"] = json!(near + 1.0);
        }
    }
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

    fn context() -> Value {
        json!({"id": 4, "kind": KIND, "settings": defaults(), "selection": [4, 6],
            "images": ["Textures/spot.png"], "playing": false})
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
    fn images_shapes_and_range_stay_consistent() {
        let mut settings = defaults();
        assert!(
            edit(&mut settings.clone(), "shape", &json!("Картинка")).is_err(),
            "no image yet"
        );
        edit(&mut settings, "texture", &json!("Textures/spot.png")).unwrap();
        assert_eq!(settings["shape"], "texture");
        edit(&mut settings, "shape", &json!("Квадрат")).unwrap();
        edit(&mut settings, "shape", &json!("Картинка")).unwrap();
        let mut ctx = context();
        ctx["settings"] = settings.clone();
        assert!(text(&section(&ctx)).contains("Textures/spot.png"));
        edit(&mut settings, "texture", &json!(NO_IMAGE)).unwrap();
        assert_eq!(settings["shape"], "disc");
        edit(&mut settings, "near", &json!(50.0)).unwrap();
        assert!(settings["far"].as_f64().unwrap() > 50.0);
        edit(&mut settings, "far", &json!(1.0)).unwrap();
        assert!(settings["near"].as_f64().unwrap() < 1.0);
        edit(&mut settings, "blend", &json!("Свет")).unwrap();
        assert_eq!(settings["blend"], "additive");
        edit(&mut settings, "projection", &json!("Параллельная")).unwrap();
        assert_eq!(settings["orthographic"], true);
        assert!(edit(&mut settings, "projection", &json!("Рыбий глаз")).is_err());
        let sent = run(&[("falloff/4", json!(0.8))]);
        assert_eq!(sets(&sent).len(), 2);
    }
}
