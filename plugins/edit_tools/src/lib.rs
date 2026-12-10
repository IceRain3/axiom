//! Edit-menu tools for scene objects: Duplicate, Copy, Cut, Paste, Paste as
//! child and Select all. Pure `project_session.*` commands behind menu
//! entries with Unity shortcuts, so an agent can rewrite or replace them.
//!
//! The clip is kept in plugin state and also put on the system clipboard,
//! so objects can be pasted into another editor window or project.
use axiom_plugin_sdk::prelude::*;
use serde::Deserialize;

const MENU: &str = "Правка";

#[derive(Default)]
struct EditTools {
    /// The last copied clip (`project_session.copy_objects` output).
    clip: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct MenuInput {
    action: String,
    /// Pasted system clipboard text when Ctrl+V ran the action.
    #[serde(default)]
    clipboard: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Selection {
    #[serde(default)]
    ids: Vec<u32>,
    #[serde(default)]
    primary: Option<u32>,
}

/// A clip from text on the system clipboard, when it is one.
fn clip_from_text(text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(text).ok()?;
    let clip = value.get("axiom_objects")?;
    clip.get("objects")?.as_array()?;
    Some(clip.clone())
}

fn selection() -> PluginResult<Selection> {
    parse(host::call("project_session.selection", json!({}))?)
}

impl EditTools {
    /// Copy the selection; returns the clipboard text, or None when
    /// nothing is selected.
    fn copy(&mut self) -> PluginResult<Option<(Vec<u32>, String)>> {
        let selection = selection()?;
        if selection.ids.is_empty() {
            return Ok(None);
        }
        let clip = host::call("project_session.copy_objects", json!({}))?;
        let text = serde_json::to_string(&json!({ "axiom_objects": clip }))
            .map_err(|error| PluginError::invalid(error.to_string()))?;
        self.clip = Some(clip);
        Ok(Some((selection.ids, text)))
    }

    fn paste(&mut self, pasted: Option<&str>, as_child: bool) -> PluginResult<()> {
        let clip = pasted
            .and_then(clip_from_text)
            .or_else(|| self.clip.clone());
        let Some(clip) = clip else {
            return Ok(());
        };
        let mut input = json!({ "clip": clip });
        if as_child {
            input["parent"] = json!(selection()?.primary);
        }
        host::call("project_session.paste_objects", input).map(|_| ())
    }

    fn run(&mut self, input: MenuInput) -> PluginResult {
        match input.action.as_str() {
            "duplicate" => {
                if !selection()?.ids.is_empty() {
                    host::call("project_session.duplicate", json!({}))?;
                }
                Ok(Value::Null)
            }
            "copy" => Ok(match self.copy()? {
                Some((_, text)) => json!({ "clipboard": text }),
                None => Value::Null,
            }),
            "cut" => Ok(match self.copy()? {
                Some((ids, text)) => {
                    host::call("project_session.request_delete", json!({ "ids": ids }))?;
                    json!({ "clipboard": text })
                }
                None => Value::Null,
            }),
            "paste" => self
                .paste(input.clipboard.as_deref(), false)
                .map(|_| Value::Null),
            "paste_child" => self
                .paste(input.clipboard.as_deref(), true)
                .map(|_| Value::Null),
            "select_all" => {
                let nodes = host::call("project_session.nodes", json!({}))?;
                let ids: Vec<u64> = nodes["nodes"]
                    .as_array()
                    .map(|nodes| {
                        nodes
                            .iter()
                            .filter_map(|node| node["id"].as_u64())
                            .collect()
                    })
                    .unwrap_or_default();
                host::call("project_session.select_many", json!({ "ids": ids }))?;
                Ok(Value::Null)
            }
            other => Err(PluginError::invalid(format!("unknown action {other}"))),
        }
    }
}

impl Plugin for EditTools {
    fn describe() -> Description {
        let entry = |label, action, shortcut| {
            MenuEntry::new(MENU, label, action)
                .shortcut(shortcut)
                .in_context_menu()
        };
        Description::new()
            .menu(entry("Дублировать", "duplicate", "Ctrl+D"))
            .menu(entry("Копировать", "copy", "Ctrl+C"))
            .menu(entry("Вырезать", "cut", "Ctrl+X"))
            .menu(entry("Вставить", "paste", "Ctrl+V"))
            .menu(entry(
                "Вставить как дочерний",
                "paste_child",
                "Ctrl+Shift+V",
            ))
            .menu(MenuEntry::new(MENU, "Выделить всё", "select_all").shortcut("Ctrl+A"))
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "menu" => self.run(parse(input)?),
            _ => Err(PluginError::new(
                "unknown_command",
                format!("no command {name}"),
            )),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.clip)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        self.clip = load_json::<Option<Value>>(state)?.flatten();
        Ok(())
    }
}

axiom_plugin!(EditTools);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Log = Rc<RefCell<Vec<(String, Value)>>>;

    fn install(selected: Vec<u32>) -> Log {
        let calls: Log = Rc::default();
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(match name {
                "project_session.selection" => {
                    json!({"ids": selected, "primary": selected.last()})
                }
                "project_session.copy_objects" => json!({"version": 1, "objects": [{"key": 0}]}),
                "project_session.nodes" => json!({"nodes": [{"id": 1}, {"id": 4}]}),
                _ => Value::Null,
            })
        });
        calls
    }

    fn names(log: &Log) -> Vec<String> {
        log.borrow().iter().map(|(name, _)| name.clone()).collect()
    }

    #[test]
    fn describes_menu_entries_with_shortcuts() {
        let description = EditTools::describe();
        assert_eq!(description.menus.len(), 6);
        assert!(description.menus.iter().all(|entry| entry.menu == MENU));
        assert_eq!(description.menus[0].shortcut.as_deref(), Some("Ctrl+D"));
        assert!(description.menus[0].context);
        assert!(description
            .commands
            .iter()
            .any(|command| command.name == "menu"));
    }

    #[test]
    fn copy_cut_and_paste_round_trip_through_the_clipboard() {
        let log = install(vec![2, 3]);
        let mut plugin = EditTools::default();
        let copied = plugin.invoke("menu", json!({"action": "copy"})).unwrap();
        let text = copied["clipboard"].as_str().unwrap().to_owned();
        assert!(clip_from_text(&text).is_some());

        // Ctrl+V with the editor's clip on the system clipboard.
        plugin = EditTools::default();
        plugin
            .invoke("menu", json!({"action": "paste", "clipboard": text}))
            .unwrap();
        // Paste as child goes under the primary selection.
        plugin
            .invoke(
                "menu",
                json!({"action": "paste_child", "clipboard": "plain text"}),
            )
            .unwrap();
        plugin.invoke("menu", json!({"action": "cut"})).unwrap();
        let calls = log.borrow().clone();
        let paste: Vec<&Value> = calls
            .iter()
            .filter(|(name, _)| name == "project_session.paste_objects")
            .map(|(_, input)| input)
            .collect();
        // The first paste came from the system clipboard; there was no
        // internal clip yet, so plain text in the second one is ignored.
        assert_eq!(paste.len(), 1);
        assert!(paste[0].get("parent").is_none());
        assert_eq!(paste[0]["clip"]["version"], 1);
        assert!(calls.contains(&(
            "project_session.request_delete".into(),
            json!({"ids": [2, 3]})
        )));
        // After Cut the internal clip pastes under the primary.
        plugin
            .invoke("menu", json!({"action": "paste_child"}))
            .unwrap();
        let last = log.borrow().last().cloned().unwrap();
        assert_eq!(last.0, "project_session.paste_objects");
        assert_eq!(last.1["parent"], 3);
        mock::clear();
    }

    #[test]
    fn duplicate_and_select_all_and_empty_selection() {
        let log = install(vec![]);
        let mut plugin = EditTools::default();
        assert_eq!(
            plugin.invoke("menu", json!({"action": "copy"})).unwrap(),
            Value::Null
        );
        plugin
            .invoke("menu", json!({"action": "duplicate"}))
            .unwrap();
        plugin.invoke("menu", json!({"action": "paste"})).unwrap();
        plugin
            .invoke("menu", json!({"action": "select_all"}))
            .unwrap();
        assert!(plugin.invoke("menu", json!({"action": "nope"})).is_err());
        assert_eq!(
            names(&log),
            [
                "project_session.selection",
                "project_session.selection",
                "project_session.nodes",
                "project_session.select_many"
            ]
        );
        assert_eq!(log.borrow()[3].1, json!({"ids": [1, 4]}));
        mock::clear();

        let log = install(vec![5]);
        plugin
            .invoke("menu", json!({"action": "duplicate"}))
            .unwrap();
        assert_eq!(names(&log)[1], "project_session.duplicate");
        mock::clear();
    }
}
