//! A WASM provider of the editor's `inspector_view` role: name and transform
//! of the selected object, or the selected file. Components (camera,
//! collider, script, material) are drawn below by the section plugins.
//! Every edit goes through `project_session.*` commands.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "inspector";

#[derive(Default)]
struct Inspector;

fn number(value: &Value, pointer: &str) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

fn object_panel(object: &Value) -> Vec<Ui> {
    let id = object["id"].as_u64().unwrap_or(0);
    let name = object["name"].as_str().unwrap_or_default();
    let mut children = vec![
        Ui::heading(name.to_string()),
        Ui::text_input("Имя", name, &format!("rename/{id}")),
        Ui::separator(),
        Ui::label("Позиция"),
        Ui::row((0..3).map(|axis| {
            Ui::number(
                ["X", "Y", "Z"][axis],
                number(object, &format!("/transform/translation/{axis}")),
                0.05,
                &format!("translation/{id}/{axis}"),
            )
        })),
        Ui::label("Поворот, °"),
        Ui::row((0..3).map(|axis| {
            Ui::number(
                ["X", "Y", "Z"][axis],
                number(object, &format!("/transform/rotation/{axis}")).to_degrees(),
                1.0,
                &format!("rotation/{id}/{axis}"),
            )
        })),
        Ui::number(
            "Масштаб",
            number(object, "/transform/scale"),
            0.01,
            &format!("scale/{id}"),
        ),
    ];
    children.push(Ui::separator());
    children.push(Ui::button("Удалить объект…", &format!("delete/{id}")));
    children
}

fn panel(context: &Value) -> Ui {
    if let Some(object) = context.get("object").filter(|value| value.is_object()) {
        return Ui::column(object_panel(object));
    }
    if let Some(file) = context.get("file").filter(|value| value.is_object()) {
        return Ui::column(file_panel(file));
    }
    Ui::label("Ничего не выбрано")
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "folder" => "Папка",
        "scene" => "Сцена",
        "script" => "Скрипт",
        "shader" => "Шейдер",
        "image" => "Изображение",
        "model" => "Модель",
        "audio" => "Аудио",
        "data" => "Данные",
        "text" => "Текст",
        _ => "Файл",
    }
}

/// A selected resource: name, kind, size, uses by the scene and a preview.
fn file_panel(file: &Value) -> Vec<Ui> {
    let path = file["path"].as_str().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or(path);
    let kind = file["kind"].as_str().unwrap_or("file");
    let mut info = kind_name(kind).to_string();
    if file["dir"] != true {
        info = format!("{info} · {} байт", file["size"].as_u64().unwrap_or(0));
    }
    let mut children = vec![
        Ui::heading(name.to_string()),
        Ui::hint(format!("Assets/{path}")),
        Ui::label(info),
    ];
    let uses: Vec<&str> = file["uses"]
        .as_array()
        .map(|uses| uses.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !uses.is_empty() {
        children.push(Ui::label(format!("Используется: {}", uses.join(", "))));
    }
    if kind == "image" {
        children.push(Ui::separator());
        children.push(Ui::image(path, 220.0));
    }
    if let Some(text) = file["text"].as_str() {
        children.push(Ui::separator());
        let rows = text.lines().count().clamp(3, 24) as u32;
        children.push(Ui::text_area("", text, rows, kind != "text", "preview").read_only());
    }
    children
}

fn parse_id(text: &str) -> PluginResult<u64> {
    text.parse()
        .map_err(|_| PluginError::invalid(format!("not an object id: {text}")))
}

fn event(event: UiEvent) -> PluginResult<()> {
    if event.panel != PANEL {
        return Err(PluginError::invalid(format!("no panel {}", event.panel)));
    }
    let parts: Vec<&str> = event.action.split('/').collect();
    let value = &event.value;
    let float = || {
        value
            .as_f64()
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    let object = |id: u64| host::call("project_session.object", json!({ "id": id }));
    match parts.as_slice() {
        ["rename", id] => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected a name"))?;
            host::call(
                "project_session.rename",
                json!({"id": parse_id(id)?, "name": name}),
            )?;
        }
        [field @ ("translation" | "rotation"), id, axis] => {
            let id = parse_id(id)?;
            let axis: usize = axis
                .parse()
                .ok()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?;
            let mut transform = object(id)?["transform"].clone();
            let number = if *field == "rotation" {
                float()?.to_radians()
            } else {
                float()?
            };
            transform[*field][axis] = json!(number);
            host::call(
                "project_session.set_transform",
                json!({"id": id, "transform": transform}),
            )?;
        }
        ["scale", id] => {
            let id = parse_id(id)?;
            let mut transform = object(id)?["transform"].clone();
            transform["scale"] = json!(float()?);
            host::call(
                "project_session.set_transform",
                json!({"id": id, "transform": transform}),
            )?;
        }
        [field @ ("fov" | "main"), id] => {
            let id = parse_id(id)?;
            let camera = object(id)?["camera"].clone();
            if camera.is_null() {
                return Err(PluginError::invalid("the object has no camera"));
            }
            let mut settings = camera["settings"].clone();
            let mut main = camera["main"].as_bool().unwrap_or(false);
            if *field == "fov" {
                settings["fov_degrees"] = json!(float()?);
            } else {
                main = value
                    .as_bool()
                    .ok_or_else(|| PluginError::invalid("expected true or false"))?;
            }
            host::call(
                "project_session.edit_camera",
                json!({"id": id, "settings": settings, "main": main}),
            )?;
        }
        ["delete", id] => {
            host::call(
                "project_session.request_delete",
                json!({"id": parse_id(id)?}),
            )?;
        }
        _ => {
            return Err(PluginError::invalid(format!(
                "unknown action {}",
                event.action
            )))
        }
    }
    Ok(())
}

impl Plugin for Inspector {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Инспектор (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(panel(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(Inspector);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn object() -> Value {
        json!({
            "id": 2, "name": "Player", "parent": null,
            "transform": {"translation": [1.0, 2.0, 3.0], "rotation": [0.0, 0.0, 0.0], "scale": 1.0},
            "camera": {"settings": {"fov_degrees": 60.0}, "main": false},
            "collider": {"node": 2, "half_extents": [0.5, 0.5, 0.5], "dynamic": true},
            "script": "scripts/player.rhai", "material": null, "materials": []
        })
    }

    #[test]
    fn edits_transform_and_camera_from_the_current_object() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.object" {
                object()
            } else {
                Value::Null
            })
        });
        let mut plugin = Inspector;
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"object": object(), "file": null}}),
            )
            .unwrap();
        let text = tree.to_string();
        assert!(text.contains("translation/2/1"));
        assert!(!text.contains("fov/2"), "camera is a separate section");
        let send =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        plugin
            .invoke("ui_event", send("translation/2/1", json!(5.0)))
            .unwrap();
        plugin
            .invoke("ui_event", send("rotation/2/0", json!(90.0)))
            .unwrap();
        plugin
            .invoke("ui_event", send("main/2", json!(true)))
            .unwrap();
        let calls = calls.borrow();
        let edits: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect();
        assert_eq!(
            edits[0].1["transform"]["translation"],
            json!([1.0, 5.0, 3.0])
        );
        let rotation = edits[1].1["transform"]["rotation"][0].as_f64().unwrap();
        assert!((rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert_eq!(edits[2].0, "project_session.edit_camera");
        assert_eq!(edits[2].1["main"], true);
        assert_eq!(edits[2].1["settings"]["fov_degrees"], 60.0);
        mock::clear();
    }

    #[test]
    fn renders_files_and_empty_selection() {
        let mut plugin = Inspector;
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": {"object": null, "file": {"path": "a.txt", "size": 3}}}))
            .unwrap();
        assert_eq!(tree["children"][0]["text"], "a.txt");
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"object": null, "file": {
                "path": "Art/sky.png", "size": 9, "dir": false, "kind": "image", "text": null,
                "uses": ["материал «Sky»"]}}}),
            )
            .unwrap();
        assert_eq!(tree["children"][0]["text"], "sky.png");
        assert_eq!(tree["children"][5]["type"], "image");
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": {"object": null, "file": {
                "path": "Scripts/a.rhai", "size": 9, "dir": false, "kind": "script", "text": "fn start(ctx) { ctx }",
                "uses": []}}}))
            .unwrap();
        assert_eq!(tree["children"][4]["read_only"], true);
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": null}))
            .unwrap();
        assert_eq!(tree["type"], "label");
        assert!(plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "translation/2/7", "value": 1})
            )
            .is_err());
    }
}
