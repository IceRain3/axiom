//! A WASM provider of the Inspector's `script_section` role: create or
//! attach a Rhai script, edit its source with a code field, save and detach.
//! Saving checks that the file still matches what was shown, so changes
//! made elsewhere are never overwritten.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";

#[derive(Default)]
struct ScriptSection;

/// FNV-1a; identifies the source text a code field was rendered from.
fn fingerprint(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

fn panel(context: Option<&Value>) -> Ui {
    let Some(context) = context else {
        return Ui::label("Нет объекта");
    };
    let id = context["id"].as_u64().unwrap_or(0);
    let Some(path) = context["path"].as_str() else {
        if let Some(reason) = context["attach_blocked"].as_str() {
            return Ui::label(format!("Скрипт: {reason}"));
        }
        let scripts: Vec<String> = context["scripts"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let mut children = vec![
            Ui::label("Скрипт (Rhai)"),
            Ui::text_input("Новый скрипт", "", &format!("create/{id}")),
        ];
        if !scripts.is_empty() {
            let mut options = vec!["—".to_string()];
            options.extend(scripts);
            children.push(Ui::select(
                "Подключить",
                "—",
                options,
                &format!("attach/{id}"),
            ));
        }
        return Ui::column(children);
    };
    let mut children = vec![Ui::label(format!("Скрипт: {path}"))];
    match context["source"].as_str() {
        Some(source) => {
            children.push(Ui::text_area(
                "Код (сохраняется при выходе из поля)",
                source,
                14,
                true,
                &format!("save/{id}/{}", fingerprint(source)),
            ));
        }
        None => children.push(Ui::label(format!(
            "Не удалось прочитать: {}",
            context["error"].as_str().unwrap_or("?")
        ))),
    }
    children.push(Ui::button("Отключить скрипт", &format!("detach/{id}")));
    Ui::column(children)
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
    let parse_id = |text: &str| -> PluginResult<u64> {
        text.parse()
            .map_err(|_| PluginError::invalid(format!("bad id {text}")))
    };
    let parts: Vec<&str> = event.action.split('/').collect();
    match parts.as_slice() {
        ["create", id] => {
            let name = text()?.trim();
            if name.is_empty() {
                return Ok(());
            }
            host::call(
                "project_session.create_script",
                json!({"id": parse_id(id)?, "name": name}),
            )?;
        }
        ["attach", id] => {
            let path = text()?;
            if path != "—" {
                host::call(
                    "project_session.attach_script",
                    json!({"id": parse_id(id)?, "path": path}),
                )?;
            }
        }
        ["detach", id] => {
            host::call(
                "project_session.set_script",
                json!({"id": parse_id(id)?, "path": null}),
            )?;
        }
        ["save", id, shown] => {
            let current = host::call("project_session.script", json!({ "id": parse_id(id)? }))?;
            let path = current["path"]
                .as_str()
                .ok_or_else(|| PluginError::invalid("the object has no script"))?;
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

    fn context(source: &str) -> Value {
        json!({"id": 2, "path": "Scripts/a.rhai", "source": source, "error": null, "scripts": ["Scripts/a.rhai"], "attach_blocked": "has a script"})
    }

    #[test]
    fn saves_only_over_the_source_that_was_shown() {
        let on_disk = Rc::new(RefCell::new(SOURCE.to_string()));
        let writes = Rc::new(RefCell::new(Vec::new()));
        let (disk, log) = (on_disk.clone(), writes.clone());
        mock::install(move |name, input| match name {
            "project_session.script" => Ok(context(&disk.borrow())),
            _ => {
                log.borrow_mut().push((name.to_owned(), input));
                Ok(Value::Null)
            }
        });
        let mut plugin = ScriptSection;
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": context(SOURCE)}),
            )
            .unwrap();
        let action = tree["children"][1]["action"].as_str().unwrap().to_owned();
        assert!(tree["children"][1]["code"].as_bool().unwrap());
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": "fn start(ctx) { ctx }"}),
            )
            .unwrap();
        assert_eq!(writes.borrow()[0].1["original"], SOURCE);
        // Someone else changed the file: the stale text is refused.
        *on_disk.borrow_mut() = "// changed elsewhere".into();
        let error = plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": "x"}),
            )
            .unwrap_err();
        assert_eq!(error.code, "stale");
        assert_eq!(writes.borrow().len(), 1);
        mock::clear();
    }

    #[test]
    fn offers_create_and_attach_without_a_script() {
        let tree = panel(Some(
            &json!({"id": 5, "path": null, "scripts": ["Scripts/a.rhai"], "attach_blocked": null}),
        ));
        let text = serde_json::to_string(&tree).unwrap();
        assert!(text.contains("create/5") && text.contains("attach/5"));
    }
}
