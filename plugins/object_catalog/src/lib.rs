//! A WASM provider of the `object_catalog_view` role: the Add Object
//! window (Unity's GameObject menu as a catalog). Categories on the left,
//! search on top and a tile per object type; a click creates it through
//! `project_session.add_object` under the window's target and closes the
//! window. Other plugins' object types can be added here without touching
//! the editor.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{assets_action, AssetsAction};

const PANEL: &str = "catalog";
const GRID: &str = "items";

/// (type for `add_object`, title, icon, hint, category).
const ITEMS: [(&str, &str, &str, &str, &str); 26] = [
    (
        "empty",
        "Empty Object",
        "empty",
        "Пустой объект: группа или точка привязки",
        "empty",
    ),
    ("cube", "Cube", "cube", "Куб 1×1×1", "3d"),
    ("sphere", "Sphere", "sphere", "Сфера диаметром 1", "3d"),
    ("cylinder", "Cylinder", "cylinder", "Цилиндр", "3d"),
    (
        "capsule",
        "Capsule",
        "capsule",
        "Капсула: тело персонажа",
        "3d",
    ),
    ("plane", "Plane", "plane", "Плоскость: пол или земля", "3d"),
    ("quad", "Quad", "quad", "Квадрат 1×1", "2d"),
    ("circle", "Circle", "circle", "Круг", "2d"),
    (
        "directional_light",
        "Directional Light",
        "directional_light",
        "Направленный свет, как солнце: вся сцена и тени",
        "light",
    ),
    (
        "point_light",
        "Point Light",
        "point_light",
        "Точечный свет, как лампа: во все стороны",
        "light",
    ),
    (
        "spot_light",
        "Spot Light",
        "spot_light",
        "Прожектор: конус света",
        "light",
    ),
    (
        "audio_source",
        "Audio Source",
        "speaker",
        "Звук или музыка: wav, ogg, mp3",
        "audio",
    ),
    (
        "particle_system",
        "Particle System",
        "particles",
        "Огонь, искры, дым, магия",
        "effects",
    ),
    ("camera", "Camera", "camera", "Вид игрока в игре", "camera"),
    (
        "canvas",
        "Canvas",
        "canvas",
        "Холст интерфейса: кнопки, панели",
        "canvas",
    ),
    ("text", "Text", "ui_text", "Надпись", "canvas"),
    ("image", "Image", "ui_image", "Картинка или цвет", "canvas"),
    (
        "button",
        "Button",
        "ui_button",
        "Кнопка с надписью",
        "canvas",
    ),
    (
        "toggle",
        "Toggle",
        "ui_toggle",
        "Флажок с подписью",
        "canvas",
    ),
    (
        "slider",
        "Slider",
        "ui_slider",
        "Ползунок с полосой и ручкой",
        "canvas",
    ),
    (
        "scrollbar",
        "Scrollbar",
        "scrollbar",
        "Полоса прокрутки",
        "canvas",
    ),
    (
        "scroll_view",
        "Scroll View",
        "scroll_rect",
        "Список с прокруткой: кладите строки в Content",
        "canvas",
    ),
    (
        "dropdown",
        "Dropdown",
        "dropdown",
        "Выпадающий список",
        "canvas",
    ),
    (
        "input_field",
        "Input Field",
        "input_field",
        "Поле, в которое печатают",
        "canvas",
    ),
    (
        "panel",
        "Panel",
        "ui_image",
        "Подложка во весь холст",
        "canvas",
    ),
    (
        "event_system",
        "Event System",
        "event_system",
        "Мышь и клавиши для объектов",
        "canvas",
    ),
];

/// (id, name) in display order; "all" lists everything.
const CATEGORIES: [(&str, &str); 9] = [
    ("all", "Все объекты"),
    ("empty", "Пустой"),
    ("3d", "3D-объекты"),
    ("2d", "2D"),
    ("light", "Свет"),
    ("audio", "Аудио"),
    ("effects", "Эффекты"),
    ("camera", "Камера"),
    ("canvas", "UI"),
];

#[derive(Default)]
struct Catalog {
    category: String,
    search: String,
    error: String,
}

type Item = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

fn items() -> impl Iterator<Item = &'static Item> {
    ITEMS.iter().filter(|item| !item.0.is_empty())
}

fn category_name(id: &str) -> &'static str {
    CATEGORIES
        .iter()
        .find(|(key, _)| *key == id)
        .map_or("Все объекты", |(_, name)| name)
}

impl Catalog {
    fn category(&self) -> &str {
        if self.category.is_empty() {
            "all"
        } else {
            &self.category
        }
    }

    /// Items of the category, or matches in every category when searching.
    fn shown(&self) -> Vec<&'static Item> {
        let query = self.search.trim().to_lowercase();
        items()
            .filter(|(kind, title, _, hint, category)| {
                if query.is_empty() {
                    self.category() == "all" || *category == self.category()
                } else {
                    [*kind, *title, *hint, category_name(category)]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query))
                }
            })
            .collect()
    }

    fn ui(&self, context: &Value) -> Ui {
        let place = match context["parent_name"].as_str() {
            Some(name) => format!("внутрь «{name}»"),
            None => "в корень сцены".into(),
        };
        let searching = !self.search.trim().is_empty();
        let categories = CATEGORIES.iter().map(|(id, name)| {
            let count = items().filter(|item| *id == "all" || item.4 == *id).count();
            let badge = if count == 0 {
                "скоро".to_owned()
            } else {
                count.to_string()
            };
            Ui::button(format!("{name}  ·  {badge}"), &format!("category/{id}"))
                .selected(!searching && self.category() == *id)
        });
        let shown = self.shown();
        let title = if searching {
            format!("Найдено: {}", shown.len())
        } else {
            category_name(self.category()).to_owned()
        };
        let grid = Assets {
            id: GRID.into(),
            items: shown
                .iter()
                .map(|(kind, title, icon, hint, category)| {
                    let mut item = AssetItem::new(*kind, *title, icon)
                        .detail(format!("{} · {hint}", category_name(category)));
                    item.draggable = false;
                    item
                })
                .collect(),
            size: 80.0,
            empty: "Ничего не найдено".into(),
            footer: if self.error.is_empty() {
                "Клик — создать  ·  Esc — закрыть".into()
            } else {
                self.error.clone()
            },
            ..Assets::default()
        };
        Ui::column([
            Ui::row([Ui::heading("Добавить объект"), Ui::label(place)]),
            Ui::text_input("", self.search.clone(), "search")
                .with_hint("Поиск: куб, свет, камера…")
                .live(),
            Ui::split(
                "catalog",
                180.0,
                Ui::column(categories),
                Ui::column([Ui::heading(title), Ui::assets(grid)]),
            ),
        ])
    }

    fn create(&mut self, kind: &str) -> PluginResult<()> {
        if !items().any(|item| item.0 == kind) {
            return Err(PluginError::invalid(format!("unknown object type {kind}")));
        }
        let target = host::call("project_session.add_object_target", json!({}))?;
        if !target["open"].as_bool().unwrap_or(false) {
            return Ok(());
        }
        let created = host::call(
            "project_session.add_object",
            json!({"type": kind, "parent": target["parent"], "at": target["at"]}),
        );
        match created {
            Ok(_) => {
                self.error.clear();
                self.search.clear();
                host::call("project_session.close_add_object", json!({}))?;
                Ok(())
            }
            // Shown in the footer; the window stays open.
            Err(error) => {
                self.error = error.message;
                Ok(())
            }
        }
    }
}

impl Plugin for Catalog {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Добавить объект (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(self.ui(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                if let Some((grid, action)) = assets_action(&event.action, &event.value) {
                    if grid != GRID {
                        return Err(PluginError::invalid(format!("no widget {grid}")));
                    }
                    match action {
                        AssetsAction::Select(Some(kind)) | AssetsAction::Open(kind) => {
                            self.create(&kind)?
                        }
                        _ => {}
                    }
                    return Ok(Value::Null);
                }
                match event.action.split_once('/') {
                    Some(("category", id)) if CATEGORIES.iter().any(|(key, _)| *key == id) => {
                        self.category = id.to_owned();
                        self.search.clear();
                    }
                    None if event.action == "search" => {
                        self.search = event
                            .value
                            .as_str()
                            .ok_or_else(|| PluginError::invalid("search expects text"))?
                            .chars()
                            .take(64)
                            .collect();
                    }
                    _ => {
                        return Err(PluginError::invalid(format!(
                            "unknown action {}",
                            event.action
                        )))
                    }
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
        }
    }
}

axiom_plugin!(Catalog);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn event(action: &str, value: Value) -> Value {
        json!({"panel": PANEL, "action": action, "value": value})
    }

    #[test]
    fn categories_and_search_filter_the_tiles() {
        let mut catalog = Catalog::default();
        assert_eq!(catalog.shown().len(), 26);
        catalog
            .invoke("ui_event", event("category/light", Value::Null))
            .unwrap();
        let kinds: Vec<_> = catalog.shown().iter().map(|item| item.0).collect();
        assert_eq!(kinds, ["directional_light", "point_light", "spot_light"]);
        catalog
            .invoke("ui_event", event("search", json!("ИСКРЫ")))
            .unwrap();
        let kinds: Vec<_> = catalog.shown().iter().map(|item| item.0).collect();
        assert_eq!(kinds, ["particle_system"], "search spans every category");
        let tree = serde_json::to_string(&catalog.ui(&json!({"parent_name": "Car"}))).unwrap();
        for part in [
            "Найдено: 1",
            "внутрь «Car»",
            "particle_system",
            "Эффекты  ·  1",
        ] {
            assert!(tree.contains(part), "{part}: {tree}");
        }
        catalog
            .invoke("ui_event", event("category/canvas", Value::Null))
            .unwrap();
        let kinds: Vec<_> = catalog.shown().iter().map(|item| item.0).collect();
        assert_eq!(kinds.first(), Some(&"canvas"));
        assert!(kinds.len() == 12 && kinds.contains(&"scroll_view"));
        assert!(catalog
            .invoke("ui_event", event("category/nope", Value::Null))
            .is_err());
    }

    #[test]
    fn a_click_creates_under_the_target_and_closes() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input.clone()));
            match name {
                "project_session.add_object_target" => Ok(
                    json!({"open": true, "parent": 7, "parent_name": "Car", "at": [0.0, 0.0, 0.0]}),
                ),
                "project_session.add_object" if input["type"] == "camera" => {
                    Err(PluginError::invalid("a scene has one camera too many"))
                }
                "project_session.add_object" => Ok(json!({"id": 9})),
                _ => Ok(Value::Null),
            }
        });
        let mut catalog = Catalog::default();
        let (action, value) = AssetsAction::Select(Some("point_light".into())).to_event(GRID);
        catalog.invoke("ui_event", event(&action, value)).unwrap();
        // A failure stays in the footer; the window stays open.
        let (action, value) = AssetsAction::Open("camera".into()).to_event(GRID);
        catalog.invoke("ui_event", event(&action, value)).unwrap();
        assert!(catalog.error.contains("camera too many"));
        let (action, value) = AssetsAction::Select(Some("rm -rf".into())).to_event(GRID);
        assert!(catalog.invoke("ui_event", event(&action, value)).is_err());
        let sent = sent.borrow();
        let names: Vec<&str> = sent.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            [
                "project_session.add_object_target",
                "project_session.add_object",
                "project_session.close_add_object",
                "project_session.add_object_target",
                "project_session.add_object",
            ]
        );
        assert_eq!(
            sent[1].1,
            json!({"type": "point_light", "parent": 7, "at": [0.0, 0.0, 0.0]})
        );
        mock::clear();
    }
}
