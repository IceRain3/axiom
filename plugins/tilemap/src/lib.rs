//! A WASM provider of the Inspector's `tilemap_section` role: Unity's Tilemap —
//! a palette of tiles painted into the cells of the parent Grid.
use axiom_plugin_sdk::form::{color, pair};
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const PANEL_TITLE: &str = "Tilemap (WASM)";
const KIND: &str = "tilemap";
const CONTEXT: &str = "project_session.tilemap";
const TITLE: &str = "Tilemap";
const ICON: &str = "tilemap";
/// Where Add Component lists it.
const MENU: &str = "Компонент/Tilemap";
/// Edits after which the effect starts over.
const RESTART_ON: &[&str] = &[];

/// The engine's defaults (tests and presets).
#[allow(dead_code)]
fn defaults() -> Value {
    json!({"palette": [], "tiles": [], "color": [1.0, 1.0, 1.0, 1.0], "anchor": [0.5, 0.5], "brush": 0})
}

const FIELDS: &[Field] = &[
    color("color", "Цвет", true),
    pair("anchor", "Якорь", 0.01, 0.0, 1.0),
];

const HINT: &str = "Двумерная карта из плиток в клетках сетки (компонент «Сетка» родителя; без него — клетки 1×1 м в плоскости XY). Добавьте тайлы в палитру (картинка целиком или клетка листа: колонки × строки и номер), выберите кисть и рисуйте в окне «Сцена»: «Рисовать» — щелчки и протяжка ставят выбранный тайл, «Стирать» — убирают; один мазок отменяется одним Ctrl+Z. Видна с компонентом «Отображение карты плиток» (добавляется вместе).";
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
    let mut options = vec![NONE.to_owned()];
    options.extend(
        context["objects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|object| Some((object["id"].as_u64()?, object["name"].as_str())))
            .filter(|(object, _)| *object != id)
            .take(500)
            .map(|(object, name)| format!("{} ({object})", name.unwrap_or("?"))),
    );
    Ui::select("", &label, options, action)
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

/// Most palette tiles.
const MAX_PALETTE: usize = 256;
/// The Scene-view brush modes, as `tilemap_brush` names them by index:
/// off, paint, erase.
const BRUSHES: [&str; 3] = ["Выкл.", "Рисовать", "Стирать"];

fn tile_options(context: &Value) -> Vec<String> {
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
    options
}

fn top_rows(settings: &Value, id: u64, context: &Value) -> Vec<Ui> {
    let mut rows = Vec::new();
    let grid = context["grid"]["name"]
        .as_str()
        .map_or("нет: клетки 1×1".to_owned(), str::to_owned);
    rows.push(Ui::property("Сетка", [Ui::label(grid)]));
    let current = match context["brush"].as_str() {
        Some("paint") => BRUSHES[1],
        Some("erase") => BRUSHES[2],
        _ => BRUSHES[0],
    };
    rows.push(Ui::property(
        "Кисть",
        [Ui::select(
            "",
            current,
            BRUSHES
                .iter()
                .map(|label| (*label).to_owned())
                .collect::<Vec<_>>(),
            &format!("brush_mode/{id}"),
        )],
    ));
    let tiles = settings["tiles"].as_array().map_or(0, Vec::len);
    rows.push(Ui::property("Клеток", [Ui::label(format!("{tiles}"))]));
    if tiles > 0 {
        rows.push(Ui::button("Очистить карту", &format!("clear/{id}")));
    }
    let palette = settings["palette"].as_array().cloned().unwrap_or_default();
    let picked = settings["brush"].as_u64().unwrap_or(0) as usize;
    let options = tile_options(context);
    for (index, tile) in palette.iter().enumerate() {
        let image = tile["image"]
            .as_str()
            .filter(|path| !path.is_empty())
            .unwrap_or(NONE);
        rows.push(Ui::property(
            format!("Тайл {}", index + 1),
            [Ui::select(
                "",
                image,
                options.clone(),
                &format!("tile_image.{index}/{id}"),
            )],
        ));
        let field = |key: &str, default: f64| tile[key].as_f64().unwrap_or(default);
        rows.push(Ui::property(
            "Лист",
            [
                Ui::number(
                    "",
                    field("columns", 1.0),
                    0.1,
                    &format!("tile_columns.{index}/{id}"),
                ),
                Ui::number(
                    "",
                    field("rows", 1.0),
                    0.1,
                    &format!("tile_rows.{index}/{id}"),
                ),
                Ui::number(
                    "",
                    field("index", 0.0),
                    0.1,
                    &format!("tile_index.{index}/{id}"),
                ),
            ],
        ));
        let mut color = [1.0f32; 4];
        for (slot, value) in color
            .iter_mut()
            .zip(tile["color"].as_array().into_iter().flatten())
        {
            *slot = value.as_f64().unwrap_or(1.0) as f32;
        }
        rows.push(Ui::property(
            "",
            [
                Ui::color("", color, &format!("tile_color.{index}/{id}")),
                Ui::button("Кисть", &format!("tile_pick.{index}/{id}")).selected(index == picked),
                Ui::button("×", &format!("tile_remove.{index}/{id}")),
            ],
        ));
    }
    if palette.len() < MAX_PALETTE {
        rows.push(Ui::button("Добавить тайл", &format!("tile_add/{id}")));
    }
    rows
}

fn bottom_rows(_settings: &Value, _id: u64, _context: &Value) -> Vec<Ui> {
    Vec::new()
}

fn edit(settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    form::apply(settings, FIELDS, key, value)
}

/// An integer from a number event, within `min..=max`.
fn whole(value: &Value, min: i64, max: i64) -> PluginResult<i64> {
    let number = value
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| PluginError::invalid("expected a number"))?;
    Ok((number.round() as i64).clamp(min, max))
}

fn edit_in(_context: &Value, settings: &mut Value, key: &str, value: &Value) -> PluginResult<()> {
    let mut palette: Vec<Value> = settings["palette"].as_array().cloned().unwrap_or_default();
    let (field, index) = match key.split_once('.') {
        Some((field, index)) => (
            field,
            Some(
                index
                    .parse::<usize>()
                    .ok()
                    .filter(|index| *index < palette.len())
                    .ok_or_else(|| PluginError::invalid("no such tile"))?,
            ),
        ),
        None => (key, None),
    };
    match (field, index) {
        ("clear", None) => {
            settings["tiles"] = json!([]);
            return Ok(());
        }
        ("tile_add", None) => {
            if palette.len() >= MAX_PALETTE {
                return Err(PluginError::invalid("at most 256 tiles"));
            }
            palette.push(json!({"image": "", "columns": 1, "rows": 1, "index": 0, "color": [1.0, 1.0, 1.0, 1.0]}));
            settings["brush"] = json!(palette.len() - 1);
        }
        ("tile_remove", Some(index)) => {
            palette.remove(index);
            // Cells of the removed tile go; later tiles move down.
            let tiles: Vec<Value> = settings["tiles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|cell| {
                    let tile = cell[2].as_u64()? as usize;
                    match tile.cmp(&index) {
                        std::cmp::Ordering::Equal => None,
                        std::cmp::Ordering::Greater => Some(json!([cell[0], cell[1], tile - 1])),
                        std::cmp::Ordering::Less => Some(cell.clone()),
                    }
                })
                .collect();
            settings["tiles"] = json!(tiles);
            let brush = settings["brush"].as_u64().unwrap_or(0) as usize;
            settings["brush"] = json!(if brush > index {
                brush - 1
            } else {
                brush.min(palette.len().saturating_sub(1))
            });
        }
        ("tile_pick", Some(index)) => settings["brush"] = json!(index),
        ("tile_image", Some(index)) => palette[index]["image"] = image_of(value)?,
        ("tile_columns" | "tile_rows", Some(index)) => {
            let tile = &mut palette[index];
            let side = if field == "tile_columns" {
                "columns"
            } else {
                "rows"
            };
            tile[side] = json!(whole(value, 1, 256)?);
            let cells = tile["columns"].as_i64().unwrap_or(1) * tile["rows"].as_i64().unwrap_or(1);
            let current = tile["index"].as_i64().unwrap_or(0);
            tile["index"] = json!(current.min(cells - 1));
        }
        ("tile_index", Some(index)) => {
            let tile = &mut palette[index];
            let cells = tile["columns"].as_i64().unwrap_or(1) * tile["rows"].as_i64().unwrap_or(1);
            tile["index"] = json!(whole(value, 0, cells - 1)?);
        }
        ("tile_color", Some(index)) => {
            let mut holder = json!({"c": palette[index]["color"].clone()});
            form::apply(&mut holder, &[color("c", "", true)], "c", value)?;
            palette[index]["color"] = holder["c"].clone();
        }
        _ => return edit(settings, key, value),
    }
    settings["palette"] = json!(palette);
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
                if key == "brush_mode" {
                    let label = event.value.as_str().unwrap_or_default();
                    let mode = match BRUSHES.iter().position(|brush| *brush == label) {
                        Some(1) => "paint",
                        Some(2) => "erase",
                        Some(_) => "off",
                        None => return Err(PluginError::invalid(format!("unknown brush {label}"))),
                    };
                    return call("tilemap_brush", json!({"id": id, "mode": mode}));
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
                    edit_in(&context, &mut settings, key, &event.value)?;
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
            "objects": [{"id": 4, "name": "Map"}, {"id": 6, "name": "Hero"}, {"id": 7, "name": "Door"}],
            "images": ["Textures/tiles.png", "Textures/grass.png"],
            "grid": {"id": 2, "name": "Grid"}, "brush": null, "has_renderer": true,
            "clip_info": {"width": 320, "height": 240, "frames": 30, "duration": 1.5}, "has_mesh": true,
            "clips": {"6": ["Wave", "Run"]}, "sources": [7],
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
    fn the_palette_grows_shrinks_and_keeps_cells_consistent() {
        let ctx = context();
        let mut settings = defaults();
        for _ in 0..2 {
            edit_in(&ctx, &mut settings, "tile_add", &Value::Null).unwrap();
        }
        assert_eq!(settings["brush"], 1);
        edit_in(
            &ctx,
            &mut settings,
            "tile_image.1",
            &json!("Textures/tiles.png"),
        )
        .unwrap();
        edit_in(&ctx, &mut settings, "tile_columns.1", &json!(4.0)).unwrap();
        edit_in(&ctx, &mut settings, "tile_index.1", &json!(99.0)).unwrap();
        assert_eq!(settings["palette"][1]["index"], 3);
        edit_in(
            &ctx,
            &mut settings,
            "tile_color.0",
            &json!([1.0, 0.0, 0.0, 1.0]),
        )
        .unwrap();
        settings["tiles"] = json!([[0, 0, 0], [1, 0, 1], [2, 0, 1]]);
        edit_in(&ctx, &mut settings, "tile_remove.0", &Value::Null).unwrap();
        assert_eq!(settings["tiles"], json!([[1, 0, 0], [2, 0, 0]]));
        assert_eq!(settings["brush"], 0);
        assert!(edit_in(&ctx, &mut settings, "tile_pick.5", &Value::Null).is_err());
        let mut shown = ctx.clone();
        shown["settings"] = settings.clone();
        let ui = text(&section(&shown));
        assert!(
            ui.contains("tile_image.0/4")
                && ui.contains("Textures/tiles.png")
                && ui.contains("Grid")
        );
        edit_in(&ctx, &mut settings, "clear", &Value::Null).unwrap();
        assert_eq!(settings["tiles"], json!([]));
        let sent = run(&[
            ("brush_mode/4", json!("Рисовать")),
            ("anchor/4", json!({"axis": 0, "value": 0.0})),
        ]);
        assert!(sent.iter().any(
            |(name, input)| name == "project_session.tilemap_brush" && input["mode"] == "paint"
        ));
        assert_eq!(sets(&sent)[0]["anchor"][0], 0.0);
    }
}
