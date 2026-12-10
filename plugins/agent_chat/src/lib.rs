//! The AI agent window: settings (API address, model, key), the chat with
//! the agent's messages and the engine commands it ran, and the message
//! box. The model connection and tool execution live in the host's
//! `agent` system; this plugin only draws and sends.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "agent";
const CONTEXT: &str = "agent.status";

#[derive(Default)]
struct AgentChat {
    draft: String,
    settings_open: bool,
    show_tools: bool,
}

impl AgentChat {
    fn settings(&self, status: &Value) -> Vec<Ui> {
        let settings = &status["settings"];
        let model = settings["model"].as_str().unwrap_or_default();
        let mut models: Vec<String> = status["models"]["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if !model.is_empty() && !models.iter().any(|name| name == model) {
            models.insert(0, model.to_owned());
        }
        let mut rows = vec![
            Ui::property(
                "Адрес API",
                [Ui::text_input(
                    "",
                    settings["endpoint"].as_str().unwrap_or_default(),
                    "endpoint",
                )
                .with_hint("http://127.0.0.1:1234/v1")],
            ),
            if models.is_empty() {
                Ui::property(
                    "Модель",
                    [Ui::text_input("", model, "model_name").with_hint("имя модели")],
                )
            } else {
                Ui::property("Модель", [Ui::select("", model, models, "model")])
            },
            Ui::property("", [Ui::button("Обновить список моделей", "refresh")]),
            Ui::property(
                "Ключ API",
                [Ui::text_input("", "", "key").with_hint(
                    if settings["has_key"].as_bool().unwrap_or(false) {
                        "сохранён; «-» — удалить"
                    } else {
                        "не нужен для локальных моделей"
                    },
                )],
            ),
            Ui::property(
                "Шагов на ответ",
                [Ui::number(
                    "",
                    settings["max_steps"].as_f64().unwrap_or(24.0),
                    1.0,
                    "max_steps",
                )],
            ),
        ];
        if let Some(error) = status["models"]["error"].as_str() {
            rows.push(Ui::hint(format!("Список моделей: {error}")));
        }
        rows.push(Ui::hint(
            "Любой сервер с OpenAI-совместимым API: LM Studio, llama.cpp, Ollama (/v1), vLLM или \
             облачный HTTPS. Настройки и ключ хранятся у вас в профиле, не в проекте.",
        ));
        rows
    }

    fn panel(&self, status: &Value) -> Ui {
        if status.is_null() {
            return Ui::hint("Агент недоступен в этом редакторе.");
        }
        let busy = status["busy"].as_bool().unwrap_or(false);
        let model = status["settings"]["model"].as_str().unwrap_or_default();
        let mut rows = vec![Ui::row([
            Ui::heading("ИИ-агент"),
            Ui::label(if model.is_empty() {
                "модель не выбрана".to_owned()
            } else {
                model.to_owned()
            }),
            Ui::button("Настройки", "settings").selected(self.settings_open),
            Ui::button("Новый чат", "clear").disabled(busy),
        ])];
        if self.settings_open || model.is_empty() {
            rows.extend(self.settings(status));
        }
        let log = status["log"].as_array().cloned().unwrap_or_default();
        if log.is_empty() {
            rows.push(Ui::hint(
                "Попросите что-нибудь сделать в сцене: «поставь три точечных света над ареной», \
                 «добавь игроку прыжок на пробел», «почему орб не собирается?». Агент видит объекты, \
                 файлы и настройки и меняет их командами движка; весь ответ отменяется одним Ctrl+Z.",
            ));
        }
        let tools = log.iter().filter(|entry| entry["kind"] == "tool").count();
        if tools > 0 {
            rows.push(Ui::checkbox(
                format!("Показывать команды агента ({tools})"),
                self.show_tools,
                "show_tools",
            ));
        }
        for entry in &log {
            let text = entry["text"].as_str().unwrap_or_default().to_owned();
            match entry["kind"].as_str().unwrap_or_default() {
                "user" => rows.push(Ui::label(format!("Вы: {text}"))),
                "assistant" => rows.push(Ui::label(text)),
                "tool" if self.show_tools => {
                    let mark = if entry["ok"].as_bool().unwrap_or(false) {
                        "✓"
                    } else {
                        "✗"
                    };
                    rows.push(Ui::hint(format!("{mark} {text}")));
                }
                "tool" => {}
                "error" => rows.push(Ui::label(format!("Ошибка: {text}"))),
                _ => rows.push(Ui::hint(text)),
            }
        }
        if busy {
            let seconds = status["seconds"].as_f64().unwrap_or(0.0);
            let steps = status["steps"].as_u64().unwrap_or(0);
            rows.push(Ui::row([
                Ui::label(format!("Модель думает… {seconds:.0} с · команд: {steps}")),
                Ui::button("Стоп", "stop"),
            ]));
        }
        rows.push(Ui::text_area("", self.draft.clone(), 3, false, "draft"));
        rows.push(Ui::row([Ui::button("Отправить", "send").disabled(busy)]));
        Ui::column(rows)
    }

    fn save(&self, change: impl FnOnce(&mut Value)) -> PluginResult<()> {
        let status = host::call(CONTEXT, json!({}))?;
        let mut settings = status["settings"].clone();
        if let Some(object) = settings.as_object_mut() {
            object.remove("has_key");
        }
        settings["api_key"] = json!("");
        change(&mut settings);
        host::call("agent.set_settings", json!({ "settings": settings }))?;
        Ok(())
    }
}

impl Plugin for AgentChat {
    fn describe() -> Description {
        Description::new().panel_with_context(PANEL, "ИИ-агент", CONTEXT)
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(self.panel(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel != PANEL {
                    return Err(PluginError::invalid(format!("no panel {}", event.panel)));
                }
                let text = || {
                    event
                        .value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| PluginError::invalid("expected text"))
                };
                match event.action.as_str() {
                    "draft" => self.draft = text()?.chars().take(20_000).collect(),
                    "send" => {
                        if !self.draft.trim().is_empty() {
                            host::call("agent.send", json!({ "text": self.draft }))?;
                            self.draft.clear();
                        }
                    }
                    "stop" => {
                        host::call("agent.stop", json!({}))?;
                    }
                    "clear" => {
                        host::call("agent.clear", json!({}))?;
                    }
                    "settings" => self.settings_open = !self.settings_open,
                    "show_tools" => self.show_tools = event.value.as_bool().unwrap_or(false),
                    "refresh" => {
                        host::call("agent.refresh_models", json!({}))?;
                    }
                    "endpoint" => {
                        let value = text()?;
                        self.save(|settings| settings["endpoint"] = json!(value.trim()))?;
                        host::call("agent.refresh_models", json!({}))?;
                    }
                    "model" | "model_name" => {
                        let value = text()?;
                        self.save(|settings| settings["model"] = json!(value.trim()))?;
                    }
                    "key" => {
                        let value = text()?;
                        if !value.is_empty() {
                            self.save(|settings| settings["api_key"] = json!(value.trim()))?;
                        }
                    }
                    "max_steps" => {
                        let steps = event
                            .value
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?
                            .round()
                            .clamp(1.0, 200.0);
                        self.save(|settings| settings["max_steps"] = json!(steps as u32))?;
                    }
                    other => return Err(PluginError::invalid(format!("unknown action {other}"))),
                }
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(AgentChat);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn status() -> Value {
        json!({"busy": false, "seconds": null, "steps": 0,
        "settings": {"endpoint": "http://127.0.0.1:1234/v1", "model": "qwen", "max_steps": 24,
            "temperature": 0.3, "has_key": false},
        "models": {"list": ["llama", "qwen"]},
        "log": [
            {"kind": "user", "text": "добавь куб", "ok": true},
            {"kind": "tool", "text": "project_session.add_object {}", "tool": "engine_call", "ok": true},
            {"kind": "assistant", "text": "Готово.", "ok": true}
        ]})
    }

    #[test]
    fn draws_the_chat_settings_and_progress() {
        let mut chat = AgentChat::default();
        let text = serde_json::to_string(&chat.panel(&status())).unwrap();
        for part in [
            "Вы: добавь куб",
            "Готово.",
            "команды агента (1)",
            "Отправить",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert!(
            !text.contains("project_session.add_object"),
            "tools hidden by default"
        );
        chat.show_tools = true;
        chat.settings_open = true;
        let text = serde_json::to_string(&chat.panel(&status())).unwrap();
        assert!(text.contains("✓ project_session.add_object") && text.contains("Адрес API"));
        let mut busy = status();
        busy["busy"] = json!(true);
        busy["seconds"] = json!(3.2);
        let text = serde_json::to_string(&chat.panel(&busy)).unwrap();
        assert!(text.contains("Модель думает… 3 с") && text.contains("\"stop\""));
        let mut fresh = status();
        fresh["settings"]["model"] = json!("");
        fresh["log"] = json!([]);
        let text = serde_json::to_string(&AgentChat::default().panel(&fresh)).unwrap();
        assert!(
            text.contains("Адрес API"),
            "settings open until a model is chosen"
        );
    }

    #[test]
    fn sends_messages_and_saves_settings_without_the_key() {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == CONTEXT {
                status()
            } else {
                Value::Null
            })
        });
        let mut chat = AgentChat::default();
        let event =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        for (action, value) in [
            ("draft", json!("поставь свет")),
            ("send", Value::Null),
            ("send", Value::Null),
            ("model", json!("llama")),
            ("key", json!("")),
            ("stop", Value::Null),
        ] {
            chat.invoke("ui_event", event(action, value)).unwrap();
        }
        assert!(chat.draft.is_empty());
        let sent = sent.borrow();
        assert_eq!(
            sent[0],
            ("agent.send".into(), json!({"text": "поставь свет"}))
        );
        let saved = sent
            .iter()
            .find(|(name, _)| name == "agent.set_settings")
            .unwrap();
        assert_eq!(saved.1["settings"]["model"], "llama");
        assert_eq!(
            saved.1["settings"]["api_key"], "",
            "the key is kept by the host"
        );
        assert!(saved.1["settings"].get("has_key").is_none());
        assert_eq!(
            sent.iter().filter(|(name, _)| name == "agent.send").count(),
            1,
            "an empty draft is not sent"
        );
        assert_eq!(sent.last().unwrap().0, "agent.stop");
        mock::clear();
    }
}
