//! A WASM provider of the Inspector's `material_section` role: assign or
//! create a material and edit it as a draft (shader, maps, colour, PBR),
//! applied with one command or reverted. Changes affect every object that
//! uses the named material, as in the built-in section.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const SHADERS: [&str; 4] = ["standard", "legacy", "unlit", "custom"];
const SIDES: [(&str, &str); 2] = [("front", "Передняя"), ("both", "Обе")];
const BLENDS: [(&str, &str); 3] = [
    ("opaque", "Непрозрачная"),
    ("cutout", "С вырезами"),
    ("alpha", "Прозрачная"),
];
const MAPS: [(&str, &str); 6] = [
    ("albedo", "Альбедо"),
    ("normal", "Нормали"),
    ("metallic_map", "Карта металличности"),
    ("roughness_map", "Карта шероховатости"),
    ("emissive_map", "Карта свечения"),
    ("occlusion_map", "Карта затенения"),
];
const NUMBERS: [&str; 4] = ["Число 1", "Число 2", "Число 3", "Число 4"];
const NONE: &str = "—";

#[derive(Default)]
struct MaterialSection {
    /// Unapplied edits: (material name, definition).
    draft: Option<(String, Value)>,
}

/// A pair of numbers of the material: its first and second axis.
fn set_pair(material: &mut Value, field: &str, usual: f64, value: &Value) -> PluginResult<()> {
    let axis = value["axis"].as_u64().filter(|axis| *axis < 2);
    let number = value["value"].as_f64().filter(|value| value.is_finite());
    let (Some(axis), Some(number)) = (axis, number) else {
        return Err(PluginError::invalid("expected an axis and a number"));
    };
    if material[field].is_null() {
        material[field] = json!([usual, usual]);
    }
    material[field][axis as usize] = json!(number);
    Ok(())
}

/// A picture of its own light is seen only with a colour of it.
fn light_up(material: &mut Value) {
    let emissive = &mut material["pbr"]["emissive"];
    let dark = |list: &Vec<Value>| list.iter().all(|part| part.as_f64() == Some(0.0));
    if emissive.as_array().is_none_or(dark) {
        *emissive = json!([1.0, 1.0, 1.0]);
    }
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
            return Ui::column([]);
        };
        let id = context["id"].as_u64().unwrap_or(0);
        let assigned = context["name"].as_str();
        // No mesh or no material: nothing here; the Inspector's Add
        // Component creates or assigns one.
        let (true, Some(name)) = (context["has_mesh"].as_bool().unwrap_or(false), assigned) else {
            return Ui::column([]);
        };
        let list = |key: &str| -> Vec<String> {
            context[key]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let resources = list("resources");
        let mut options = vec![NONE.to_string()];
        options.extend(list("materials"));
        let mut children = vec![Ui::property(
            "Материал",
            [Ui::select("", name, options, &format!("assign/{id}"))],
        )];
        if let Some(error) = context["resource_error"].as_str() {
            children.push(Ui::hint(format!("Ресурсы: {error}")));
        }
        let saved = &context["definition"];
        let (definition, dirty) = match &self.draft {
            Some((draft_name, draft)) if draft_name == name => (draft, draft != saved),
            _ => (saved, false),
        };
        let file = name.to_ascii_lowercase().ends_with(".amat");
        let mut menu = vec![
            MenuItem::new("Новый материал", &format!("new_auto/{id}"), false),
            MenuItem::new("Снять материал", &format!("assign/{id}/none"), false),
        ];
        if !file {
            menu.push(MenuItem::new(
                "Сохранить в файл",
                &format!("export/{id}"),
                false,
            ));
        }
        if definition.is_null() {
            return Ui::component(&format!("material/{id}"), name, "material", menu, children);
        }
        let field = |field: &str| format!("edit/{id}/{field}");
        let shader = definition["shader"].as_str().unwrap_or("standard");
        children.push(Ui::property(
            "Шейдер",
            [Ui::select(
                "",
                shader,
                SHADERS.iter().map(|shader| shader.to_string()),
                &field("shader"),
            )],
        ));
        if shader == "custom" {
            children.push(Ui::property(
                "WGSL",
                [resource_select(
                    "",
                    &definition["custom_shader"],
                    &resources,
                    true,
                    field("custom_shader"),
                )],
            ));
        }
        let tint = |index: usize| number(definition, &format!("/tint/{index}"), 1.0) as f32;
        children.push(Ui::property(
            "Цвет",
            [Ui::color(
                "",
                [tint(0), tint(1), tint(2), tint(3)],
                &field("tint"),
            )],
        ));
        let sides = definition["sides"].as_str().unwrap_or("front");
        children.push(Ui::property(
            "Стороны",
            [Ui::select(
                "",
                SIDES
                    .iter()
                    .find(|(key, _)| *key == sides)
                    .map_or(SIDES[0].1, |(_, label)| label),
                SIDES.iter().map(|(_, label)| label.to_string()),
                &field("sides"),
            )],
        ));
        let blend = definition["blend"].as_str().unwrap_or("opaque");
        children.push(Ui::property(
            "Поверхность",
            [Ui::select(
                "",
                BLENDS
                    .iter()
                    .find(|(key, _)| *key == blend)
                    .map_or(BLENDS[0].1, |(_, label)| label),
                BLENDS.iter().map(|(_, label)| label.to_string()),
                &field("blend"),
            )],
        ));
        if blend == "alpha" {
            children.push(Ui::property(
                "Непрозрачность",
                [Ui::slider(
                    "",
                    f64::from(tint(3)),
                    0.0,
                    1.0,
                    &field("opacity"),
                )],
            ));
        }
        if blend == "cutout" {
            children.push(Ui::property(
                "Порог выреза",
                [Ui::slider(
                    "",
                    number(definition, "/cutoff", 0.5),
                    0.0,
                    1.0,
                    &field("cutoff"),
                )],
            ));
        }
        if shader == "custom" {
            for (index, label) in NUMBERS.into_iter().enumerate() {
                children.push(Ui::property(
                    label,
                    [Ui::number(
                        "",
                        number(definition, &format!("/values/{index}"), 0.0),
                        0.01,
                        &field(&format!("value{index}")),
                    )],
                ));
            }
        }
        for (key, label) in MAPS {
            children.push(Ui::property(
                label,
                [resource_select(
                    "",
                    &definition[key],
                    &resources,
                    false,
                    field(key),
                )],
            ));
        }
        for (label, key, usual) in [
            ("Повтор картинки", "tiling", 1.0),
            ("Сдвиг картинки", "offset", 0.0),
        ] {
            let pair = (0..2).map(|axis| number(definition, &format!("/{key}/{axis}"), usual));
            children.push(Ui::property(
                label,
                [Ui::vector(pair, 0.05, &field(key))
                    .with_hint("Сколько раз картинки материала повторяются на поверхности и насколько сдвинуты, вширь и ввысь")],
            ));
        }
        children.push(Ui::property(
            "Сила нормалей",
            [Ui::slider(
                "",
                number(definition, "/normal_strength", 1.0),
                0.0,
                2.0,
                &field("normal_strength"),
            )],
        ));
        children.push(Ui::property(
            "Нормаль Y ↕",
            [Ui::checkbox(
                "",
                definition["normal_flip_y"].as_bool().unwrap_or(false),
                &field("normal_flip_y"),
            )],
        ));
        children.push(Ui::property(
            "Металличность",
            [Ui::slider(
                "",
                number(definition, "/pbr/metallic", 0.0),
                0.0,
                1.0,
                &field("metallic"),
            )],
        ));
        children.push(Ui::property(
            "Шероховатость",
            [Ui::slider(
                "",
                number(definition, "/pbr/roughness", 0.5),
                0.045,
                1.0,
                &field("roughness"),
            )],
        ));
        children.push(Ui::property(
            "Матовость",
            [Ui::slider(
                "",
                number(definition, "/matte", 0.0),
                0.0,
                1.0,
                &field("matte"),
            )],
        ));
        children.push(Ui::property(
            "Свечение",
            [Ui::vector(
                (0..3).map(|channel| number(definition, &format!("/pbr/emissive/{channel}"), 0.0)),
                0.01,
                &field("emissive"),
            )],
        ));
        if dirty {
            children.push(Ui::row([
                Ui::button("Применить", &format!("apply/{id}")),
                Ui::button("Отменить", &format!("revert/{id}")),
                Ui::hint("есть изменения"),
            ]));
        }
        children.push(Ui::hint(
            "Изменения влияют на все объекты с этим материалом.",
        ));
        Ui::component(
            &format!("material/{id}"),
            format!("{} (Material)", name.rsplit('/').next().unwrap_or(name)),
            "material",
            menu,
            children,
        )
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
            ["assign", id] | ["assign", id, "none"] => {
                let name = if parts.len() == 3 {
                    None
                } else {
                    value.as_str().filter(|name| *name != NONE)
                };
                let id = parse_id(id)?;
                let context = host::call("project_session.material", json!({ "id": id }))?;
                for id in targets(&context, id) {
                    host::call(
                        "project_session.assign_material",
                        json!({"id": id, "name": name}),
                    )?;
                }
                self.draft = None;
            }
            ["new_auto", id] => {
                let context = host::call("project_session.material", json!({"id": parse_id(id)?}))?;
                let taken: Vec<&str> = context["materials"]
                    .as_array()
                    .map(|list| list.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                let name = (1..1000)
                    .map(|number| format!("Material {number}"))
                    .find(|name| {
                        !taken.contains(&name.as_str())
                            && !taken.contains(&format!("Materials/{name}.amat").as_str())
                    })
                    .ok_or_else(|| PluginError::invalid("no free material name"))?;
                // New materials are files (Materials/<name>.amat).
                host::call(
                    "project_session.create_material",
                    json!({"folder": "Materials", "name": name, "id": parse_id(id)?}),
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
            ["export", id] => {
                let context = host::call("project_session.material", json!({"id": parse_id(id)?}))?;
                let name = context["name"]
                    .as_str()
                    .ok_or_else(|| PluginError::invalid("no material assigned"))?;
                host::call("project_session.export_material", json!({ "name": name }))?;
                self.draft = None;
            }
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
                    "custom_shader" | "albedo" | "normal" | "metallic_map" | "roughness_map"
                    | "emissive_map" | "occlusion_map" => {
                        draft[*field] = json!(path(value));
                        if *field == "emissive_map" && !draft[*field].is_null() {
                            light_up(&mut draft);
                        }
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
                    "sides" => {
                        let (key, _) = SIDES
                            .iter()
                            .find(|(_, label)| value.as_str() == Some(*label))
                            .ok_or_else(|| PluginError::invalid("unknown sides"))?;
                        draft["sides"] = json!(key);
                    }
                    "blend" => {
                        let (key, _) = BLENDS
                            .iter()
                            .find(|(_, label)| value.as_str() == Some(*label))
                            .ok_or_else(|| PluginError::invalid("unknown surface"))?;
                        draft["blend"] = json!(key);
                    }
                    "cutoff" => {
                        let level = value
                            .as_f64()
                            .filter(|level| (0.0..=1.0).contains(level))
                            .ok_or_else(|| PluginError::invalid("the cutoff is 0 to 1"))?;
                        draft["cutoff"] = json!(level);
                    }
                    "opacity" => {
                        if draft["tint"].is_null() {
                            draft["tint"] = json!([1.0, 1.0, 1.0, 1.0]);
                        }
                        draft["tint"][3] = json!(float()?.clamp(0.0, 1.0));
                    }
                    "value0" | "value1" | "value2" | "value3" => {
                        let index: usize = field["value".len()..].parse().unwrap_or(0);
                        if draft["values"].is_null() {
                            draft["values"] = json!([0.0, 0.0, 0.0, 0.0]);
                        }
                        draft["values"][index] = json!(float()?);
                    }
                    "tiling" => set_pair(&mut draft, field, 1.0, value)?,
                    "offset" => set_pair(&mut draft, field, 0.0, value)?,
                    "normal_strength" => draft["normal_strength"] = json!(float()?),
                    "normal_flip_y" => {
                        draft["normal_flip_y"] = json!(value
                            .as_bool()
                            .ok_or_else(|| PluginError::invalid("expected true or false"))?)
                    }
                    "metallic" => draft["pbr"]["metallic"] = json!(float()?),
                    "roughness" => draft["pbr"]["roughness"] = json!(float()?),
                    "matte" => draft["matte"] = json!(float()?.clamp(0.0, 1.0)),
                    channel if channel.starts_with("emissive") => {
                        // "emissive" from a vector ({axis, value}) or
                        // "emissive<N>" with a number.
                        let (index, amount) = if channel == "emissive" {
                            (
                                value["axis"].as_u64().map(|axis| axis as usize),
                                value["value"].as_f64().filter(|value| value.is_finite()),
                            )
                        } else {
                            (channel["emissive".len()..].parse().ok(), float().ok())
                        };
                        let index = index
                            .filter(|index| *index < 3)
                            .ok_or_else(|| PluginError::invalid("bad emission channel"))?;
                        let amount =
                            amount.ok_or_else(|| PluginError::invalid("expected a number"))?;
                        if draft["pbr"]["emissive"].is_null() {
                            draft["pbr"]["emissive"] = json!([0.0, 0.0, 0.0]);
                        }
                        draft["pbr"]["emissive"][index] = json!(amount.max(0.0));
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

/// The object and, when it is part of a multi-selection, every selected
/// object (from a context's `selection`): edits apply to all of them.
fn targets(context: &Value, id: u64) -> Vec<u64> {
    let selection: Vec<u64> = context["selection"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect();
    if selection.contains(&id) {
        selection
    } else {
        vec![id]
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
        let wrong = json!({"panel": PANEL, "action": "edit/2/sides", "value": "Ни одной"});
        assert!(plugin.invoke("ui_event", wrong).is_err());
        send(&mut plugin, "edit/2/blend", json!("Прозрачная"));
        send(&mut plugin, "edit/2/opacity", json!(0.25));
        send(&mut plugin, "edit/2/shader", json!("custom"));
        send(&mut plugin, "edit/2/value2", json!(1.5));
        send(&mut plugin, "edit/2/roughness", json!(0.9));
        send(&mut plugin, "edit/2/albedo", json!("T/a.png"));
        send(&mut plugin, "edit/2/emissive1", json!(2.0));
        send(
            &mut plugin,
            "edit/2/tiling",
            json!({"axis": 1, "value": 8.0}),
        );
        send(
            &mut plugin,
            "edit/2/offset",
            json!({"axis": 0, "value": 0.5}),
        );
        send(&mut plugin, "edit/2/occlusion_map", json!("Images/ao.png"));
        send(&mut plugin, "edit/2/sides", json!("Обе"));
        assert!(
            applied.borrow().is_empty(),
            "drafts are not applied immediately"
        );
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context()}))
            .unwrap();
        let text = tree.to_string();
        assert!(text.contains("apply/2"));
        assert!(text.contains("edit/2/opacity") && text.contains("edit/2/value3"));
        assert!(text.contains("T/a.png"));
        send(&mut plugin, "apply/2", Value::Null);
        let applied = applied.borrow();
        assert_eq!(applied.len(), 1);
        let material = &applied[0].1["material"];
        assert_eq!(material["pbr"]["roughness"], 0.9);
        assert_eq!(material["albedo"], "T/a.png");
        assert_eq!(material["sides"], "both");
        assert_eq!(material["blend"], "alpha");
        assert_eq!(material["tint"][3], 0.25);
        assert_eq!(material["values"], json!([0.0, 0.0, 1.5, 0.0]));
        assert_eq!(material["pbr"]["emissive"], json!([0.0, 2.0, 0.0]));
        assert_eq!(material["tiling"], json!([1.0, 8.0]));
        assert_eq!(material["offset"], json!([0.5, 0.0]));
        assert_eq!(material["occlusion_map"], "Images/ao.png");
        mock::clear();
    }
}
