//! A WASM provider of the Inspector's `material_section` role: assign or
//! create a material and edit it as a draft (shader, maps, colour, PBR),
//! applied with one command or reverted. Changes affect every object that
//! uses the named material, as in the built-in section.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const SHADERS: [&str; 4] = ["standard", "legacy", "unlit", "custom"];
const MAPS: [(&str, &str); 4] = [
    ("albedo", "Текстура цвета"),
    ("normal", "Карта нормалей"),
    ("metallic_map", "Карта металличности"),
    ("roughness_map", "Карта шероховатости"),
];
const NONE: &str = "—";

#[derive(Default)]
struct MaterialSection {
    /// Unapplied edits: (material name, definition).
    draft: Option<(String, Value)>,
}

fn number(value: &Value, pointer: &str, default: f64) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(default)
}

fn resource_select(
    label: &str,
    value: &Value,
    resources: &[String],
    shader: bool,
    action: String,
) -> Ui {
    let mut options = vec![NONE.to_string()];
    options.extend(
        resources
            .iter()
            .filter(|path| path.ends_with(".wgsl") == shader)
            .cloned(),
    );
    Ui::select(label, value.as_str().unwrap_or(NONE), options, &action)
}

impl MaterialSection {
    fn panel(&self, context: Option<&Value>) -> Ui {
        let Some(context) = context else {
            return Ui::label("Нет объекта");
        };
        let id = context["id"].as_u64().unwrap_or(0);
        if !context["has_mesh"].as_bool().unwrap_or(false) {
            return Ui::label("Материал: у объекта нет меша");
        }
        let names: Vec<String> = context["materials"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let resources: Vec<String> = context["resources"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let assigned = context["name"].as_str();
        let mut options = vec![NONE.to_string()];
        options.extend(names);
        let mut children = vec![
            Ui::label("Материал (WASM)"),
            Ui::select(
                "Материал",
                assigned.unwrap_or(NONE),
                options,
                &format!("assign/{id}"),
            ),
            Ui::text_input("Новый материал", "", &format!("new/{id}")),
        ];
        if let Some(error) = context["resource_error"].as_str() {
            children.push(Ui::label(format!("Ресурсы: {error}")));
        }
        let Some(name) = assigned else {
            return Ui::column(children);
        };
        let saved = &context["definition"];
        let (definition, dirty) = match &self.draft {
            Some((draft_name, draft)) if draft_name == name => (draft, draft != saved),
            _ => (saved, false),
        };
        if definition.is_null() {
            return Ui::column(children);
        }
        let field = |field: &str| format!("edit/{id}/{field}");
        children.push(Ui::separator());
        let shader = definition["shader"].as_str().unwrap_or("standard");
        children.push(Ui::select(
            "Шейдер",
            shader,
            SHADERS.iter().map(|shader| shader.to_string()),
            &field("shader"),
        ));
        if shader == "custom" {
            children.push(resource_select(
                "Свой шейдер (WGSL)",
                &definition["custom_shader"],
                &resources,
                true,
                field("custom_shader"),
            ));
        }
        let tint = |index: usize| number(definition, &format!("/tint/{index}"), 1.0) as f32;
        children.push(Ui::color(
            "Базовый цвет",
            [tint(0), tint(1), tint(2), tint(3)],
            &field("tint"),
        ));
        for (key, label) in MAPS {
            children.push(resource_select(
                label,
                &definition[key],
                &resources,
                false,
                field(key),
            ));
        }
        children.push(Ui::slider(
            "Сила нормалей",
            number(definition, "/normal_strength", 1.0),
            0.0,
            2.0,
            &field("normal_strength"),
        ));
        children.push(Ui::checkbox(
            "Инвертировать нормаль Y",
            definition["normal_flip_y"].as_bool().unwrap_or(false),
            &field("normal_flip_y"),
        ));
        children.push(Ui::slider(
            "Металличность",
            number(definition, "/pbr/metallic", 0.0),
            0.0,
            1.0,
            &field("metallic"),
        ));
        children.push(Ui::slider(
            "Шероховатость",
            number(definition, "/pbr/roughness", 0.5),
            0.045,
            1.0,
            &field("roughness"),
        ));
        children.push(Ui::label("Свечение (линейный RGB)"));
        children.push(Ui::row((0..3).map(|channel| {
            Ui::number(
                ["R", "G", "B"][channel],
                number(definition, &format!("/pbr/emissive/{channel}"), 0.0),
                0.01,
                &field(&format!("emissive{channel}")),
            )
        })));
        if dirty {
            children.push(Ui::label("Есть неприменённые изменения"));
            children.push(Ui::row([
                Ui::button("Применить", &format!("apply/{id}")),
                Ui::button("Отменить", &format!("revert/{id}")),
            ]));
        }
        children.push(Ui::label(
            "Изменения влияют на все объекты с этим материалом.",
        ));
        Ui::column(children)
    }

    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let parts: Vec<&str> = event.action.split('/').collect();
        let parse_id = |text: &str| -> PluginResult<u64> {
            text.parse()
                .map_err(|_| PluginError::invalid(format!("bad id {text}")))
        };
        let value = &event.value;
        match parts.as_slice() {
            ["assign", id] => {
                let name = value.as_str().filter(|name| *name != NONE);
                host::call(
                    "project_session.assign_material",
                    json!({"id": parse_id(id)?, "name": name}),
                )?;
                self.draft = None;
            }
            ["new", id] => {
                let name = value.as_str().unwrap_or_default().trim();
                if !name.is_empty() {
                    host::call(
                        "project_session.new_material",
                        json!({"id": parse_id(id)?, "name": name}),
                    )?;
                    self.draft = None;
                }
            }
            ["revert", _] => self.draft = None,
            ["apply", _] => {
                if let Some((name, material)) = self.draft.take() {
                    if let Err(error) = host::call(
                        "project_session.edit_material",
                        json!({"name": name, "material": material}),
                    ) {
                        self.draft = Some((name, material));
                        return Err(error);
                    }
                }
            }
            ["edit", id, field] => {
                let context = host::call("project_session.material", json!({"id": parse_id(id)?}))?;
                let name = context["name"]
                    .as_str()
                    .ok_or_else(|| PluginError::invalid("no material assigned"))?
                    .to_owned();
                let mut draft = match self.draft.take() {
                    Some((draft_name, draft)) if draft_name == name => draft,
                    _ => context["definition"].clone(),
                };
                let path = |value: &Value| {
                    value
                        .as_str()
                        .filter(|path| *path != NONE)
                        .map(str::to_owned)
                };
                let float = || {
                    value
                        .as_f64()
                        .filter(|value| value.is_finite())
                        .ok_or_else(|| PluginError::invalid("expected a number"))
                };
                match *field {
                    "shader" => {
                        let shader = value
                            .as_str()
                            .filter(|shader| SHADERS.contains(shader))
                            .ok_or_else(|| PluginError::invalid("unknown shader"))?;
                        draft["shader"] = json!(shader);
                    }
                    "custom_shader" | "albedo" | "normal" | "metallic_map" | "roughness_map" => {
                        draft[*field] = json!(path(value));
                    }
                    "tint" => {
                        let channels: Vec<f64> = value
                            .as_array()
                            .map(|list| list.iter().filter_map(Value::as_f64).collect())
                            .unwrap_or_default();
                        if channels.len() != 4 {
                            return Err(PluginError::invalid("tint needs four channels"));
                        }
                        draft["tint"] = json!(channels);
                    }
                    "normal_strength" => draft["normal_strength"] = json!(float()?),
                    "normal_flip_y" => {
                        draft["normal_flip_y"] = json!(value
                            .as_bool()
                            .ok_or_else(|| PluginError::invalid("expected true or false"))?)
                    }
                    "metallic" => draft["pbr"]["metallic"] = json!(float()?),
                    "roughness" => draft["pbr"]["roughness"] = json!(float()?),
                    channel if channel.starts_with("emissive") => {
                        let index: usize = channel["emissive".len()..]
                            .parse()
                            .ok()
                            .filter(|index| *index < 3)
                            .ok_or_else(|| PluginError::invalid("bad emission channel"))?;
                        if draft["pbr"]["emissive"].is_null() {
                            draft["pbr"]["emissive"] = json!([0.0, 0.0, 0.0]);
                        }
                        draft["pbr"]["emissive"][index] = json!(float()?.max(0.0));
                    }
                    other => return Err(PluginError::invalid(format!("unknown field {other}"))),
                }
                self.draft = Some((name, draft));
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
}

impl Plugin for MaterialSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Материал (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").filter(|context| context.is_object());
                serde_json::to_value(self.panel(context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.draft)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(draft) = load_json(state)? {
            self.draft = draft;
        }
        Ok(())
    }
}

axiom_plugin!(MaterialSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn context() -> Value {
        json!({"id": 2, "name": "Red", "has_mesh": true, "materials": ["Red"], "resources": ["T/a.png", "S/x.wgsl"],
               "definition": {"shader": "standard", "custom_shader": null, "albedo": null, "normal": null,
                              "metallic_map": null, "roughness_map": null, "tint": [1.0, 0.0, 0.0, 1.0],
                              "pbr": {"metallic": 0.0, "roughness": 0.5, "emissive": [0.0, 0.0, 0.0]},
                              "normal_strength": 1.0, "normal_flip_y": false}})
    }

    #[test]
    fn edits_a_draft_and_applies_once() {
        let applied = Rc::new(RefCell::new(Vec::new()));
        let log = applied.clone();
        mock::install(move |name, input| match name {
            "project_session.material" => Ok(context()),
            _ => {
                log.borrow_mut().push((name.to_owned(), input));
                Ok(Value::Null)
            }
        });
        let mut plugin = MaterialSection::default();
        let send = |plugin: &mut MaterialSection, action: &str, value: Value| {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap()
        };
        send(&mut plugin, "edit/2/roughness", json!(0.9));
        send(&mut plugin, "edit/2/albedo", json!("T/a.png"));
        send(&mut plugin, "edit/2/emissive1", json!(2.0));
        assert!(
            applied.borrow().is_empty(),
            "drafts are not applied immediately"
        );
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context()}))
            .unwrap();
        let text = tree.to_string();
        assert!(text.contains("apply/2"));
        assert!(text.contains("T/a.png"));
        send(&mut plugin, "apply/2", Value::Null);
        let applied = applied.borrow();
        assert_eq!(applied.len(), 1);
        let material = &applied[0].1["material"];
        assert_eq!(material["pbr"]["roughness"], 0.9);
        assert_eq!(material["albedo"], "T/a.png");
        assert_eq!(material["pbr"]["emissive"], json!([0.0, 2.0, 0.0]));
        mock::clear();
    }
}
