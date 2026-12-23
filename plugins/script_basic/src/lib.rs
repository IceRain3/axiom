//! A WASM provider of the Inspector's `script_section` role: every script
//! component of the object (an object may hold several, like
//! MonoBehaviours), each with its enabled box, script file, public fields
//! (from the script's `fn fields()`), code field, Move Up / Move Down and
//! removal. Saving checks that the file still matches what was shown, so
//! changes made elsewhere are never overwritten.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const NONE: &str = "— нет —";

#[derive(Default)]
struct ScriptSection;

/// FNV-1a; identifies the source text a code field was rendered from.
fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// "move_speed" → "Move Speed" (Unity's ObjectNames.NicifyVariableName).
fn nice(name: &str) -> String {
    let mut out = String::new();
    let mut previous_lower = false;
    for part in name.split('_').filter(|part| !part.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        for (index, c) in part.chars().enumerate() {
            if index == 0 {
                out.extend(c.to_uppercase());
            } else {
                if c.is_uppercase() && previous_lower {
                    out.push(' ');
                }
                out.push(c);
            }
            previous_lower = c.is_lowercase();
        }
    }
    out
}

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

/// The id at the end of "Name (id)".
fn object_of(label: &str) -> Option<u64> {
    label.rsplit_once(" (")?.1.strip_suffix(')')?.parse().ok()
}

/// Files an asset field accepts ("sound" fields take audio files).
fn asset_matches(kind: &str, file_kind: &str) -> bool {
    match kind {
        "any" => true,
        "sound" => file_kind == "audio",
        other => other == file_kind,
    }
}

/// One row per public field, edited in place.
fn field_rows(context: &Value, component: &Value, id: u64, slot: u64) -> Vec<Ui> {
    let mut rows = Vec::new();
    let values = &component["values"];
    for field in component["info"]["fields"].as_array().into_iter().flatten() {
        let Some(name) = field["name"].as_str() else {
            continue;
        };
        let value = &values[name];
        let action = format!("field/{id}/{slot}/{name}");
        let label = nice(name);
        let number = |value: &Value| value.as_f64().unwrap_or_default();
        let widget = match field["kind"].as_str().unwrap_or_default() {
            "number" => Ui::number("", number(value), 0.1, &action),
            "integer" => Ui::number("", number(value).round(), 1.0, &action),
            "slider" => Ui::slider(
                "",
                number(value),
                field["min"].as_f64().unwrap_or(0.0),
                field["max"].as_f64().unwrap_or(1.0),
                &action,
            ),
            "toggle" => Ui::checkbox("", value.as_bool().unwrap_or_default(), &action),
            "text" => Ui::text_input("", value.as_str().unwrap_or_default(), &action),
            "vector" => Ui::vector(
                value.as_array().into_iter().flatten().map(number),
                0.1,
                &action,
            ),
            "color" => {
                let mut rgba = [1.0f32; 4];
                for (slot, item) in rgba.iter_mut().zip(value.as_array().into_iter().flatten()) {
                    *slot = number(item) as f32;
                }
                Ui::color("", rgba, &action)
            }
            "choice" => Ui::select(
                "",
                value.as_str().unwrap_or_default(),
                field["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                &action,
            ),
            "object" => {
                let current = value
                    .as_u64()
                    .map_or(NONE.to_owned(), |object| object_label(context, object));
                let mut options = vec![NONE.to_owned()];
                options.extend(
                    context["objects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|object| {
                            Some((object["id"].as_u64()?, object["name"].as_str()))
                        })
                        .take(1000)
                        .map(|(object, name)| format!("{} ({object})", name.unwrap_or("?"))),
                );
                Ui::select("", &current, options, &action)
            }
            "data" => {
                let script = field["asset"].as_str().unwrap_or_default();
                let current = value
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .unwrap_or(NONE);
                let mut options = vec![NONE.to_owned()];
                options.extend(
                    context["data_assets"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|asset| asset["script"] == script)
                        .filter_map(|asset| asset["path"].as_str())
                        .map(str::to_owned),
                );
                Ui::select("", current, options, &action)
            }
            "asset" => {
                let kind = field["asset"].as_str().unwrap_or("any");
                let current = value
                    .as_str()
                    .filter(|path| !path.is_empty())
                    .unwrap_or(NONE);
                let mut options = vec![NONE.to_owned()];
                options.extend(
                    context["assets"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|file| {
                            asset_matches(kind, file["kind"].as_str().unwrap_or_default())
                        })
                        .filter_map(|file| file["path"].as_str())
                        .take(1000)
                        .map(str::to_owned),
                );
                Ui::select("", current, options, &action)
            }
            _ => Ui::label("?"),
        };
        rows.push(Ui::property(label, [widget]));
    }
    rows
}

fn component_ui(context: &Value, component: &Value, count: usize) -> Ui {
    let id = context["id"].as_u64().unwrap_or(0);
    let slot = component["slot"].as_u64().unwrap_or(0);
    let path = component["path"].as_str().unwrap_or_default();
    let mut scripts: Vec<String> = context["scripts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if !scripts.iter().any(|script| script == path) {
        scripts.insert(0, path.to_owned());
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let title = format!("{} (Script)", name.strip_suffix(".rhai").unwrap_or(name));
    let mut children = vec![Ui::property(
        "Скрипт",
        [Ui::select(
            "",
            path,
            scripts,
            &format!("switch/{id}/{slot}"),
        )],
    )];
    if let Some(error) = component["info_error"].as_str() {
        children.push(Ui::hint(format!("Ошибка: {error}")));
    }
    children.extend(field_rows(context, component, id, slot));
    match component["source"].as_str() {
        Some(source) => {
            let rows = source.lines().count().clamp(6, 28) as u32;
            children.push(
                Ui::component(
                    &format!("code/{id}/{slot}"),
                    "Код",
                    "",
                    [],
                    [
                        Ui::hint("Сохраняется при выходе из поля"),
                        Ui::text_area(
                            "",
                            source,
                            rows,
                            true,
                            &format!("save/{id}/{slot}/{}", fingerprint(source)),
                        ),
                    ],
                )
                .collapsed(),
            );
        }
        None => children.push(Ui::label(format!(
            "Не удалось прочитать: {}",
            component["error"].as_str().unwrap_or("?")
        ))),
    }
    let mut menu = Vec::new();
    if component["set"]
        .as_array()
        .is_some_and(|set| !set.is_empty())
    {
        menu.push(MenuItem::new(
            "Сбросить поля",
            &format!("reset/{id}/{slot}"),
            false,
        ));
    }
    if slot > 0 {
        menu.push(MenuItem::new(
            "Выше",
            &format!("move/{id}/{slot}/{}", slot - 1),
            false,
        ));
    }
    if (slot as usize) + 1 < count {
        menu.push(MenuItem::new(
            "Ниже",
            &format!("move/{id}/{slot}/{}", slot + 1),
            false,
        ));
    }
    menu.extend([
        MenuItem::new(
            "Открыть в редакторе ОС",
            &format!("open/{id}/{slot}"),
            false,
        ),
        MenuItem::new("Показать в проекте", &format!("reveal/{id}/{slot}"), false),
        MenuItem::new("Удалить компонент", &format!("detach/{id}/{slot}"), false),
    ]);
    Ui::component(
        &format!("script/{id}/{slot}"),
        title,
        "script",
        menu,
        children,
    )
    .enabled(
        component["enabled"].as_bool().unwrap_or(true),
        &format!("enabled/{id}/{slot}"),
    )
}

fn panel(context: Option<&Value>) -> Ui {
    let Some(context) = context else {
        return Ui::column([]);
    };
    let components = context["components"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // No scripts: nothing here; the Inspector's Add Component adds them
    // and scripts can be dropped onto objects in the Hierarchy.
    match components.as_slice() {
        [] => Ui::column([]),
        [one] => component_ui(context, one, 1),
        many => Ui::column(
            many.iter()
                .map(|component| component_ui(context, component, many.len())),
        ),
    }
}

/// A field value from the Inspector widget's value, as the host expects.
fn field_value(field: &Value, value: &Value) -> PluginResult<Value> {
    let kind = field["kind"].as_str().unwrap_or_default();
    Ok(match kind {
        "vector" => {
            // A vector widget sends {axis, value}; the host wants all three.
            return Err(PluginError::invalid("vector edits need the current value"));
        }
        "integer" => json!(value
            .as_f64()
            .ok_or_else(|| PluginError::invalid("expected a number"))?
            .round() as i64),
        "object" => match value.as_str() {
            Some(NONE) => Value::Null,
            Some(label) => json!(object_of(label)
                .ok_or_else(|| PluginError::invalid(format!("bad object {label}")))?),
            None => value.clone(),
        },
        "asset" | "data" => match value.as_str() {
            Some(NONE) => json!(""),
            _ => value.clone(),
        },
        _ => value.clone(),
    })
}

fn event(event: UiEvent) -> PluginResult<()> {
    if event.panel != PANEL {
        return Err(PluginError::invalid(format!("no panel {}", event.panel)));
    }
    let text = || {
        event
            .value
            .as_str()
            .ok_or_else(|| PluginError::invalid("expected text"))
    };
    let number = |text: &str| -> PluginResult<u64> {
        text.parse()
            .map_err(|_| PluginError::invalid(format!("bad number {text}")))
    };
    let edit = |id: u64, slot: u64, change: Value| -> PluginResult<()> {
        let mut input = json!({"id": id, "slot": slot});
        if let (Some(input), Some(change)) = (input.as_object_mut(), change.as_object()) {
            input.extend(change.clone());
        }
        host::call("project_session.edit_script_component", input)?;
        Ok(())
    };
    let component = |id: u64, slot: u64| -> PluginResult<Value> {
        let context = host::call("project_session.script", json!({ "id": id }))?;
        context["components"]
            .get(slot as usize)
            .cloned()
            .ok_or_else(|| PluginError::invalid(format!("object {id} has no script {slot}")))
    };
    let parts: Vec<&str> = event.action.splitn(4, '/').collect();
    match parts.as_slice() {
        ["create", id] => {
            let name = text()?.trim();
            if name.is_empty() {
                return Ok(());
            }
            host::call(
                "project_session.create_script",
                json!({"id": number(id)?, "name": name}),
            )?;
        }
        ["attach", id] => {
            let path = text()?;
            if path != "—" {
                host::call(
                    "project_session.add_script",
                    json!({"id": number(id)?, "path": path}),
                )?;
            }
        }
        ["switch", id, slot] => edit(number(id)?, number(slot)?, json!({"path": text()?}))?,
        ["enabled", id, slot] => {
            let on = event
                .value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?;
            edit(number(id)?, number(slot)?, json!({ "enabled": on }))?;
        }
        ["move", id, slot, to] => {
            edit(number(id)?, number(slot)?, json!({"move_to": number(to)?}))?
        }
        ["detach", id, slot] => edit(number(id)?, number(slot)?, json!({"remove": true}))?,
        ["reset", id, slot] => {
            let (id, slot) = (number(id)?, number(slot)?);
            let current = component(id, slot)?;
            for name in current["set"].as_array().into_iter().flatten() {
                edit(id, slot, json!({"field": name, "value": null}))?;
            }
        }
        ["field", id, slot, name] => {
            let (id, slot) = (number(id)?, number(slot)?);
            let current = component(id, slot)?;
            let field = current["info"]["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|field| field["name"] == *name)
                .cloned()
                .ok_or_else(|| PluginError::invalid(format!("no field {name}")))?;
            let value = if field["kind"] == "vector" {
                // {axis, value}: change one component of the shown vector.
                let mut vector = current["values"][*name].clone();
                let axis = event.value["axis"].as_u64().unwrap_or(0) as usize;
                let new = event.value["value"]
                    .as_f64()
                    .ok_or_else(|| PluginError::invalid("expected a number"))?;
                match vector.as_array_mut().and_then(|items| items.get_mut(axis)) {
                    Some(item) => *item = json!(new),
                    None => return Err(PluginError::invalid("bad axis")),
                }
                vector
            } else {
                field_value(&field, &event.value)?
            };
            edit(id, slot, json!({"field": name, "value": value}))?;
        }
        [action @ ("open" | "reveal"), id, slot] => {
            let current = component(number(id)?, number(slot)?)?;
            let path = current["path"]
                .as_str()
                .ok_or_else(|| PluginError::invalid("no script"))?;
            let command = if *action == "open" {
                "project_session.open_external"
            } else {
                "project_session.select_file"
            };
            host::call(command, json!({ "path": path }))?;
        }
        ["save", id, slot, shown] => {
            let current = component(number(id)?, number(slot)?)?;
            let path = current["path"]
                .as_str()
                .ok_or_else(|| PluginError::invalid("no script"))?;
            let original = current["source"].as_str().unwrap_or_default();
            if fingerprint(original).to_string() != *shown {
                return Err(PluginError::new(
                    "stale",
                    "the file changed outside this editor; your text was not saved",
                ));
            }
            host::call(
                "project_session.write_script",
                json!({"path": path, "original": original, "source": text()?}),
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

impl Plugin for ScriptSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Скрипт (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").filter(|context| context.is_object());
                serde_json::to_value(panel(context))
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

axiom_plugin!(ScriptSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    const SOURCE: &str = "fn start(ctx) {\n    ctx\n}\n";

    fn component(slot: u64, source: &str) -> Value {
        json!({"slot": slot, "path": "Scripts/a.rhai", "enabled": true, "source": source,
            "error": null, "info_error": null, "set": ["speed"],
            "info": {"fields": [
                {"name": "speed", "kind": "number", "default": 5.0},
                {"name": "offset", "kind": "vector", "default": [0.0, 0.0, 0.0]},
                {"name": "target", "kind": "object", "default": null},
                {"name": "hit", "kind": "asset", "asset": "sound", "default": ""},
                {"name": "mode", "kind": "choice", "options": ["walk", "run"], "default": "walk"},
                {"name": "lives", "kind": "integer", "default": 3},
                {"name": "stats", "kind": "data", "asset": "Stats", "default": ""}
            ], "order": 0, "functions": ["start"], "handlers": []},
            "values": {"speed": 7.5, "offset": [0.0, 1.0, 0.0], "target": 4, "hit": "", "mode": "run", "lives": 3, "stats": ""}})
    }

    fn context(source: &str) -> Value {
        json!({"id": 2, "components": [component(0, source), component(1, source)],
            "scripts": ["Scripts/a.rhai", "Scripts/b.rhai"],
            "objects": [{"id": 2, "name": "Player"}, {"id": 4, "name": "Exit"}],
            "assets": [{"path": "Audio/hit.ogg", "kind": "audio"}, {"path": "Art/a.png", "kind": "image"}],
            "data_assets": [{"path": "Data/Goblin.adata", "script": "Stats"}, {"path": "Data/Sword.adata", "script": "Weapon"}],
            "attach_blocked": null})
    }

    fn recorder(source: Rc<RefCell<String>>) -> Rc<RefCell<Vec<(String, Value)>>> {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let log = writes.clone();
        mock::install(move |name, input| match name {
            "project_session.script" => Ok(context(&source.borrow())),
            _ => {
                log.borrow_mut().push((name.to_owned(), input));
                Ok(Value::Null)
            }
        });
        writes
    }

    fn send(plugin: &mut ScriptSection, action: &str, value: Value) -> PluginResult {
        plugin.invoke(
            "ui_event",
            json!({"panel": PANEL, "action": action, "value": value}),
        )
    }

    #[test]
    fn saves_only_over_the_source_that_was_shown() {
        let on_disk = Rc::new(RefCell::new(SOURCE.to_string()));
        let writes = recorder(on_disk.clone());
        let mut plugin = ScriptSection;
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": context(SOURCE)}),
            )
            .unwrap();
        assert_eq!(tree["type"], "column", "two script components");
        let text = tree.to_string();
        let start = text.find("save/2/1/").unwrap();
        let action = text[start..start + text[start..].find('"').unwrap()].to_owned();
        send(&mut plugin, &action, json!("fn start(ctx) { ctx }")).unwrap();
        assert_eq!(writes.borrow()[0].1["original"], SOURCE);
        // Someone else changed the file: the stale text is refused.
        *on_disk.borrow_mut() = "// changed elsewhere".into();
        let error = send(&mut plugin, &action, json!("x")).unwrap_err();
        assert_eq!(error.code, "stale");
        assert_eq!(writes.borrow().len(), 1);
        mock::clear();
    }

    #[test]
    fn components_show_fields_checkboxes_and_order_actions() {
        assert_eq!(
            serde_json::to_value(panel(Some(&json!({"id": 5, "components": []})))).unwrap(),
            json!({"type": "column", "children": []})
        );
        let tree = serde_json::to_value(panel(Some(&context(SOURCE)))).unwrap();
        let first = &tree["children"][0];
        assert_eq!(first["type"], "component");
        assert_eq!(first["enabled"], json!([true, "enabled/2/0"]));
        let text = tree.to_string();
        for needle in [
            "Speed",
            "field/2/0/speed",
            "field/2/0/offset",
            "Exit (4)",
            "Audio/hit.ogg",
            "move/2/0/1",
            "move/2/1/0",
            "detach/2/1",
            "reset/2/0",
            "switch/2/1",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
        assert!(!text.contains("Art/a.png"), "sound fields list audio only");
        assert!(
            text.contains("Data/Goblin.adata") && !text.contains("Sword"),
            "data of the field's script"
        );
        assert!(!text.contains("move/2/0/-1") && !text.contains("move/2/1/2"));
        assert_eq!(nice("move_speed"), "Move Speed");
        assert_eq!(nice("jumpHeight"), "Jump Height");
    }

    #[test]
    fn edits_go_to_the_right_component() {
        let writes = recorder(Rc::new(RefCell::new(SOURCE.to_string())));
        let mut plugin = ScriptSection;
        for (action, value) in [
            ("field/2/1/speed", json!(9.0)),
            ("field/2/1/offset", json!({"axis": 2, "value": 4.0})),
            ("field/2/0/target", json!("Exit (4)")),
            ("field/2/0/target", json!(NONE)),
            ("field/2/0/lives", json!(4.4)),
            ("enabled/2/1", json!(false)),
            ("move/2/1/0", Value::Null),
            ("detach/2/0", Value::Null),
            ("switch/2/0", json!("Scripts/b.rhai")),
            ("reset/2/1", Value::Null),
        ] {
            send(&mut plugin, action, value).unwrap();
        }
        let writes = writes.borrow();
        let inputs: Vec<&Value> = writes.iter().map(|(_, input)| input).collect();
        assert!(writes
            .iter()
            .all(|(name, _)| name == "project_session.edit_script_component"));
        assert_eq!(
            inputs[0],
            &json!({"id": 2, "slot": 1, "field": "speed", "value": 9.0})
        );
        assert_eq!(inputs[1]["value"], json!([0.0, 1.0, 4.0]));
        assert_eq!(inputs[2]["value"], json!(4));
        assert_eq!(inputs[3]["value"], Value::Null);
        assert_eq!(inputs[4]["value"], json!(4));
        assert_eq!(inputs[5], &json!({"id": 2, "slot": 1, "enabled": false}));
        assert_eq!(inputs[6], &json!({"id": 2, "slot": 1, "move_to": 0}));
        assert_eq!(inputs[7], &json!({"id": 2, "slot": 0, "remove": true}));
        assert_eq!(inputs[8]["path"], "Scripts/b.rhai");
        assert_eq!(
            inputs[9],
            &json!({"id": 2, "slot": 1, "field": "speed", "value": null})
        );
        drop(writes);
        assert!(send(&mut plugin, "field/2/0/nope", json!(1)).is_err());
        assert!(send(&mut plugin, "field/2/7/speed", json!(1)).is_err());
        mock::clear();
    }
}
