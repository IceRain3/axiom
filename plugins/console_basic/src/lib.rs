//! A WASM provider of the editor's `console_view` role: the Unity-style
//! Console tab. The host passes `project_session.console` as the context;
//! filters, search and collapse are view state kept by this plugin.
use axiom_plugin_sdk::prelude::*;
use axiom_plugin_sdk::ui::{assets_action, AssetsAction};

const PANEL: &str = "console";
const LIST: &str = "log";
const LEVELS: [&str; 3] = ["info", "warning", "error"];

struct Console {
    /// Shown levels: info, warning, error.
    show: [bool; 3],
    collapse: bool,
    search: String,
    /// Selected entry `seq` (or the first `seq` of a collapsed group).
    selected: Option<String>,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            show: [true; 3],
            collapse: false,
            search: String::new(),
            selected: None,
        }
    }
}

/// One console line (or a collapsed group of identical lines).
struct Row<'a> {
    entry: &'a Value,
    count: usize,
}

fn text(entry: &Value, key: &str) -> String {
    entry
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn level_index(entry: &Value) -> usize {
    LEVELS
        .iter()
        .position(|level| entry["level"] == *level)
        .unwrap_or(0)
}

fn seq(entry: &Value) -> String {
    entry["seq"].as_u64().unwrap_or(0).to_string()
}

fn location(entry: &Value) -> Option<String> {
    let path = entry.get("path").and_then(Value::as_str)?;
    Some(match entry.get("line").and_then(Value::as_u64) {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    })
}

impl Console {
    fn rows<'a>(&self, entries: &'a [Value]) -> Vec<Row<'a>> {
        let needle = self.search.to_lowercase();
        let mut rows: Vec<Row> = Vec::new();
        for entry in entries {
            if !self.show[level_index(entry)] {
                continue;
            }
            if !needle.is_empty() && !text(entry, "text").to_lowercase().contains(&needle) {
                continue;
            }
            if self.collapse {
                if let Some(row) = rows.iter_mut().find(|row| {
                    row.entry["level"] == entry["level"]
                        && row.entry["text"] == entry["text"]
                        && row.entry["path"] == entry["path"]
                        && row.entry["line"] == entry["line"]
                }) {
                    row.count += 1;
                    continue;
                }
            }
            rows.push(Row { entry, count: 1 });
        }
        rows
    }

    fn panel(&self, context: &Value) -> Ui {
        let empty = Vec::new();
        let entries = context["entries"].as_array().unwrap_or(&empty);
        let count = |level: &str| context["counts"][level].as_u64().unwrap_or(0);
        let toolbar = Ui::row([
            Ui::button("Очистить", "clear"),
            Ui::button("Свернуть", "collapse").selected(self.collapse),
            Ui::button("Очищать при запуске", "clear_on_play")
                .selected(context["clear_on_play"].as_bool().unwrap_or(true)),
            Ui::text_input("", self.search.clone(), "search")
                .with_hint("🔍 Поиск")
                .live(),
            Ui::button(format!("💬 {}", count("info")), "show/info").selected(self.show[0]),
            Ui::button(format!("⚠ {}", count("warning")), "show/warning").selected(self.show[1]),
            Ui::button(format!("⛔ {}", count("error")), "show/error").selected(self.show[2]),
        ]);
        let rows = self.rows(entries);
        // Newest at the bottom like Unity; keep at most 500 rows on screen.
        let shown = &rows[rows.len().saturating_sub(500)..];
        let items = shown
            .iter()
            .map(|row| {
                let first_line = text(row.entry, "text")
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                let mut detail = text(row.entry, "time");
                if let Some(at) = location(row.entry) {
                    detail = format!("{detail}  {at}");
                }
                if row.count > 1 {
                    detail = format!("{detail}  ×{}", row.count);
                }
                let mut item =
                    AssetItem::new(seq(row.entry), first_line, &text(row.entry, "level"))
                        .detail(detail);
                item.draggable = false;
                item
            })
            .collect();
        let selected = self
            .selected
            .clone()
            .filter(|id| shown.iter().any(|row| &seq(row.entry) == id));
        let list = Ui::assets(Assets {
            id: LIST.into(),
            items,
            selected: selected.clone(),
            view: AssetView::List,
            menu: vec![
                MenuItem::new("Открыть скрипт", "open", true),
                MenuItem::new("Очистить", "clear", false),
            ],
            empty: if entries.is_empty() {
                "Консоль пуста. Здесь появятся print() из скриптов, предупреждения и ошибки.".into()
            } else {
                "Нет сообщений под текущий фильтр.".into()
            },
            footer: if context["playing"].as_bool().unwrap_or(false) {
                "▶ Идёт игра".into()
            } else {
                String::new()
            },
            ..Assets::default()
        });
        let body = match selected.and_then(|id| shown.iter().find(|row| seq(row.entry) == id)) {
            Some(row) => {
                let entry = row.entry;
                let mut details = vec![Ui::row([
                    Ui::icon(&text(entry, "level")),
                    Ui::label(format!(
                        "{} · {}",
                        text(entry, "time"),
                        text(entry, "source")
                    )),
                ])];
                if let Some(at) = location(entry) {
                    details.push(Ui::button(format!("Открыть {at}"), "open_selected"));
                }
                details
                    .push(Ui::text_area("", text(entry, "text"), 6, false, "details").read_only());
                Ui::split("console_split", 520.0, list, Ui::column(details))
            }
            None => list,
        };
        Ui::column([toolbar, body])
    }

    fn entry(&self, context: &Value, id: &str) -> Option<Value> {
        context["entries"]
            .as_array()?
            .iter()
            .find(|entry| seq(entry) == id)
            .cloned()
    }

    fn open(&self, entry: &Value) -> PluginResult {
        let path = entry
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| PluginError::invalid("у сообщения нет файла"))?;
        host::call("project_session.select_file", json!({ "path": path }))?;
        host::call("project_session.open_external", json!({ "path": path }))?;
        Ok(Value::Null)
    }

    fn event(&mut self, event: UiEvent) -> PluginResult {
        if let Some((list, action)) = assets_action(&event.action, &event.value) {
            if list != LIST {
                return Err(PluginError::invalid(format!("unknown widget {list}")));
            }
            return match action {
                AssetsAction::Select(id) => {
                    self.selected = id;
                    Ok(Value::Null)
                }
                AssetsAction::Open(id) => {
                    self.selected = Some(id.clone());
                    match self.lookup(&id)? {
                        Some(entry) if entry.get("path").is_some_and(Value::is_string) => {
                            self.open(&entry)
                        }
                        _ => Ok(Value::Null),
                    }
                }
                AssetsAction::Menu { action, id } => match (action.as_str(), id) {
                    ("clear", _) => self.clear(),
                    ("open", Some(id)) => match self.lookup(&id)? {
                        Some(entry) => self.open(&entry),
                        None => Ok(Value::Null),
                    },
                    _ => Ok(Value::Null),
                },
                _ => Ok(Value::Null),
            };
        }
        match event.action.as_str() {
            "clear" => self.clear(),
            "collapse" => {
                self.collapse = !self.collapse;
                Ok(Value::Null)
            }
            "clear_on_play" => {
                let console =
                    host::call("project_session.console", json!({})).unwrap_or(Value::Null);
                let on = console["clear_on_play"].as_bool().unwrap_or(true);
                host::call(
                    "project_session.console_settings",
                    json!({ "clear_on_play": !on }),
                )?;
                Ok(Value::Null)
            }
            "search" => {
                self.search = event.value.as_str().unwrap_or_default().to_owned();
                Ok(Value::Null)
            }
            "open_selected" => {
                let id = self
                    .selected
                    .clone()
                    .ok_or_else(|| PluginError::invalid("ничего не выбрано"))?;
                match self.lookup(&id)? {
                    Some(entry) => self.open(&entry),
                    None => Ok(Value::Null),
                }
            }
            action => match action.strip_prefix("show/") {
                Some(level) => {
                    let index = LEVELS
                        .iter()
                        .position(|known| *known == level)
                        .ok_or_else(|| PluginError::invalid(format!("unknown level {level}")))?;
                    self.show[index] = !self.show[index];
                    Ok(Value::Null)
                }
                None => Err(PluginError::invalid(format!("unknown action {action}"))),
            },
        }
    }

    fn lookup(&self, id: &str) -> std::result::Result<Option<Value>, PluginError> {
        let console = host::call("project_session.console", json!({}))?;
        Ok(self.entry(&console, id))
    }

    fn clear(&mut self) -> PluginResult {
        self.selected = None;
        host::call("project_session.clear_console", json!({}))?;
        Ok(Value::Null)
    }
}

impl Plugin for Console {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Console (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                serde_json::to_value(self.panel(&input["context"]))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                self.event(event)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(Console);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({
            "entries": [
                {"seq": 1, "level": "info", "source": "script", "text": "hello", "path": "Scripts/a.rhai", "line": 3, "time": "10:00:00"},
                {"seq": 2, "level": "info", "source": "script", "text": "hello", "path": "Scripts/a.rhai", "line": 3, "time": "10:00:01"},
                {"seq": 3, "level": "error", "source": "script", "text": "Scripts/a.rhai: boom (line 7)", "path": "Scripts/a.rhai", "line": 7, "time": "10:00:02"},
                {"seq": 4, "level": "warning", "source": "editor", "text": "careful", "path": null, "line": null, "time": "10:00:03"}
            ],
            "counts": {"info": 2, "warning": 1, "error": 1},
            "playing": false,
            "clear_on_play": true
        })
    }

    fn items(tree: &Value) -> Vec<String> {
        let list = &tree["children"][1];
        let list = if list["type"] == "split" {
            &list["left"]
        } else {
            list
        };
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn filters_collapses_searches_and_opens() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(match name {
                "project_session.console" => context(),
                _ => Value::Null,
            })
        });
        let mut plugin = Console::default();
        let panel = |plugin: &mut Console| {
            plugin
                .invoke("ui_panel", json!({"panel": PANEL, "context": context()}))
                .unwrap()
        };
        let event = |plugin: &mut Console, action: &str, value: Value| {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap()
        };
        assert_eq!(items(&panel(&mut plugin)).len(), 4);
        event(&mut plugin, "collapse", Value::Null);
        let tree = panel(&mut plugin);
        assert_eq!(
            items(&tree),
            ["hello", "Scripts/a.rhai: boom (line 7)", "careful"]
        );
        assert!(tree.to_string().contains("×2"));
        event(&mut plugin, "show/info", Value::Null);
        assert_eq!(items(&panel(&mut plugin)).len(), 2);
        event(&mut plugin, "search", json!("BOOM"));
        assert_eq!(
            items(&panel(&mut plugin)),
            ["Scripts/a.rhai: boom (line 7)"]
        );
        // Selecting shows details; double click opens the script.
        event(&mut plugin, "log:select", json!({"id": "3"}));
        let tree = panel(&mut plugin);
        assert_eq!(tree["children"][1]["type"], "split");
        assert!(tree.to_string().contains("Открыть Scripts/a.rhai:7"));
        event(&mut plugin, "log:open", json!({"id": "3"}));
        event(&mut plugin, "clear_on_play", Value::Null);
        event(&mut plugin, "clear", Value::Null);
        let names: Vec<String> = calls
            .borrow()
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        assert!(names.contains(&"project_session.select_file".to_owned()));
        assert!(names.contains(&"project_session.open_external".to_owned()));
        assert!(calls
            .borrow()
            .iter()
            .any(|(name, input)| name == "project_session.console_settings"
                && input == &json!({"clear_on_play": false})));
        assert_eq!(names.last().unwrap(), "project_session.clear_console");
        mock::clear();
    }
}
