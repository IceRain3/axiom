//! A WASM provider of the editor's `explorer_view` role: a folder tree of
//! project resources built from `project_session.files`, with selection
//! through `project_session.select_file`.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{tree_action, TreeAction};
use serde::Deserialize;
use std::collections::BTreeSet;

const PANEL: &str = "explorer";
const TREE: &str = "files";

#[derive(Deserialize)]
struct Entry {
    path: String,
    dir: bool,
    #[serde(default)]
    size: u64,
}

#[derive(Deserialize, Default)]
struct Files {
    #[serde(default)]
    entries: Vec<Entry>,
    #[serde(default)]
    truncated: bool,
    #[serde(default)]
    selected: Option<String>,
}

#[derive(Default)]
struct Explorer {
    collapsed: BTreeSet<String>,
}

impl Explorer {
    fn rows(&self, files: &Files) -> Vec<TreeRow> {
        files
            .entries
            .iter()
            .filter(|entry| {
                // Hidden when any ancestor folder is collapsed.
                let mut prefix = String::new();
                for part in entry
                    .path
                    .split('/')
                    .collect::<Vec<_>>()
                    .iter()
                    .rev()
                    .skip(1)
                    .rev()
                {
                    if !prefix.is_empty() {
                        prefix.push('/');
                    }
                    prefix.push_str(part);
                    if self.collapsed.contains(&prefix) {
                        return false;
                    }
                }
                true
            })
            .map(|entry| {
                let depth = entry.path.matches('/').count() as u32;
                let name = entry.path.rsplit('/').next().unwrap_or(&entry.path);
                let label = if entry.dir {
                    format!("📁 {name}")
                } else {
                    format!("{name}  ·  {} Б", entry.size)
                };
                let mut row = TreeRow::new(entry.path.clone(), label, depth);
                row.draggable = false;
                if entry.dir {
                    row = row.expandable(!self.collapsed.contains(&entry.path));
                }
                row
            })
            .collect()
    }

    fn panel(&self, files: Option<Files>) -> Ui {
        let Some(files) = files else {
            return Ui::label("Нет открытого проекта");
        };
        let mut children = vec![Ui::tree(Tree {
            id: TREE.into(),
            rows: self.rows(&files),
            selected: files.selected.clone(),
            ..Tree::default()
        })];
        if files.truncated {
            children.push(Ui::label("Показаны не все файлы: проект слишком большой"));
        }
        Ui::column(children)
    }
}

impl Plugin for Explorer {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Файлы (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let files = match input.get("context") {
                    None | Some(Value::Null) => None,
                    Some(context) => Some(parse::<Files>(context.clone())?),
                };
                serde_json::to_value(self.panel(files))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                match tree_action(&event.action, &event.value).map(|(_, action)| action) {
                    Some(TreeAction::Toggle(path)) => {
                        if !self.collapsed.remove(&path) {
                            self.collapsed.insert(path);
                        }
                    }
                    Some(TreeAction::Select(Some(path))) => {
                        // Folders toggle; files become the selection.
                        match host::call("project_session.select_file", json!({ "path": path })) {
                            Ok(_) => {}
                            Err(_) if !path.contains('.') => {
                                if !self.collapsed.remove(&path) {
                                    self.collapsed.insert(path);
                                }
                            }
                            Err(error) => return Err(error),
                        }
                    }
                    Some(TreeAction::Select(None)) => {}
                    _ => {
                        return Err(PluginError::invalid(format!(
                            "unsupported action {}",
                            event.action
                        )))
                    }
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.collapsed)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(collapsed) = load_json(state)? {
            self.collapsed = collapsed;
        }
        Ok(())
    }
}

axiom_plugin!(Explorer);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;

    fn files() -> Value {
        json!({"entries": [
            {"path": "models", "dir": true, "size": 0},
            {"path": "models/cube.json", "dir": false, "size": 120},
            {"path": "readme.txt", "dir": false, "size": 10}
        ], "truncated": false, "selected": null})
    }

    #[test]
    fn folders_collapse_and_files_select() {
        mock::install(|name, input| match name {
            "project_session.select_file" if input["path"] == "readme.txt" => Ok(Value::Null),
            _ => Err(PluginError::new(
                "command_failed",
                "resource is not a regular file",
            )),
        });
        let mut plugin = Explorer::default();
        let panel = |plugin: &mut Explorer| {
            plugin
                .invoke("ui_panel", json!({"panel": PANEL, "context": files()}))
                .unwrap()["children"][0]["rows"]
                .as_array()
                .unwrap()
                .len()
        };
        assert_eq!(panel(&mut plugin), 3);
        let (action, value) = TreeAction::Select(Some("models".into())).to_event(TREE);
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
            .unwrap();
        assert_eq!(panel(&mut plugin), 2);
        let (action, value) = TreeAction::Select(Some("readme.txt".into())).to_event(TREE);
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
            .unwrap();
        mock::clear();
    }
}
