//! A WASM provider of the Inspector's `asset_section` role: details of the
//! resource selected in the Project window. Material files (`.amat`) are
//! edited here and saved at once — every object using the file changes
//! with it (one undo step per edit). Sounds can be listened to; images and
//! meshes show their size.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const SHADERS: [&str; 4] = ["standard", "legacy", "unlit", "custom"];
const MAPS: [(&str, &str); 4] = [
    ("albedo", "Альбедо"),
    ("normal", "Нормали"),
    ("metallic_map", "Металл, карта"),
    ("roughness_map", "Шерох., карта"),
];
const NONE: &str = "—";

#[derive(Default)]
struct AssetSection {
    /// The material file the panel shows; events edit it.
    path: Option<String>,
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
    action: &str,
) -> Ui {
    let mut options = vec![NONE.to_string()];
    options.extend(
        resources
            .iter()
            .filter(|path| path.ends_with(".wgsl") == shader)
            .cloned(),
    );
    Ui::select(label, value.as_str().unwrap_or(NONE), options, action)
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn material_panel(context: &Value) -> Ui {
    let path = context["path"].as_str().unwrap_or_default();
    let definition = &context["material"];
    let resources: Vec<String> = context["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let shader = definition["shader"].as_str().unwrap_or("standard");
    let mut rows = vec![Ui::property(
        "Шейдер",
        [Ui::select(
            "",
            shader,
            SHADERS.iter().map(|shader| shader.to_string()),
            "shader",
        )],
    )];
    if shader == "custom" {
        rows.push(Ui::property(
            "WGSL",
            [resource_select(
                "",
                &definition["custom_shader"],
                &resources,
                true,
                "custom_shader",
            )],
        ));
    }
    let tint = |index: usize| number(definition, &format!("/tint/{index}"), 1.0) as f32;
    rows.push(Ui::property(
        "Цвет",
        [Ui::color("", [tint(0), tint(1), tint(2), tint(3)], "tint")],
    ));
    for (key, label) in MAPS {
        rows.push(Ui::property(
            label,
            [resource_select(
                "",
                &definition[key],
                &resources,
                false,
                key,
            )],
        ));
    }
    rows.push(Ui::property(
        "Сила нормалей",
        [Ui::slider(
            "",
            number(definition, "/normal_strength", 1.0),
            0.0,
            2.0,
            "normal_strength",
        )],
    ));
    rows.push(Ui::property(
        "Металличность",
        [Ui::slider(
            "",
            number(definition, "/pbr/metallic", 0.0),
            0.0,
            1.0,
            "metallic",
        )],
    ));
    rows.push(Ui::property(
        "Шероховатость",
        [Ui::slider(
            "",
            number(definition, "/pbr/roughness", 0.5),
            0.045,
            1.0,
            "roughness",
        )],
    ));
    rows.push(Ui::property(
        "Свечение",
        [Ui::vector(
            (0..3).map(|channel| number(definition, &format!("/pbr/emissive/{channel}"), 0.0)),
            0.01,
            "emissive",
        )],
    ));
    rows.push(Ui::hint(
        "Изменения сохраняются в файл сразу и видны на всех объектах с этим материалом. \
         Перетащите файл на объект в Иерархии или Сцене, чтобы назначить его.",
    ));
    Ui::component(
        "asset/material",
        format!("{} (Material)", file_name(path)),
        "material",
        [],
        rows,
    )
}

fn panel(context: &Value) -> Ui {
    if let Some(error) = context["error"].as_str() {
        return Ui::hint(format!("Не удалось прочитать: {error}"));
    }
    match context["kind"].as_str() {
        Some("material") if context["material"].is_object() => material_panel(context),
        Some("audio") if context["audio"].is_object() => {
            let audio = &context["audio"];
            let playing = context["previewing"].as_bool().unwrap_or(false);
            Ui::component(
                "asset/audio",
                "Аудиоклип",
                "audio",
                [],
                [
                    Ui::property(
                        "Длительность",
                        [Ui::label(format!(
                            "{:.2} с",
                            number(audio, "/seconds", 0.0)
                        ))],
                    ),
                    Ui::property(
                        "Частота",
                        [Ui::label(format!(
                            "{} Гц",
                            number(audio, "/sample_rate", 0.0)
                        ))],
                    ),
                    Ui::property(
                        "Прослушать",
                        [if playing {
                            Ui::button("■ Стоп", "stop")
                        } else {
                            Ui::button("▶ Играть", "play")
                        }],
                    ),
                ],
            )
        }
        Some("image") if context["image"].is_object() => Ui::component(
            "asset/image",
            "Изображение",
            "image",
            [],
            [Ui::property(
                "Размер",
                [Ui::label(format!(
                    "{} × {} px",
                    number(context, "/image/width", 0.0),
                    number(context, "/image/height", 0.0)
                ))],
            )],
        ),
        Some("model") if context["model_file"].is_object() => {
            let model = &context["model_file"];
            let prefab = model["prefab"].as_str().unwrap_or_default();
            let mut rows = Vec::new();
            if model["imported"].as_bool().unwrap_or(false) {
                rows.push(Ui::property("Префаб", [Ui::label(prefab)]));
                let clips: Vec<String> = model["clips"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|clip| match clip["name"].as_str() {
                        Some(name) => format!(
                            "{name} · {:.1} с",
                            clip["duration"].as_f64().unwrap_or_default()
                        ),
                        None => {
                            format!("⚠ {}", clip["error"].as_str().unwrap_or("клип не читается"))
                        }
                    })
                    .collect();
                if !clips.is_empty() {
                    rows.push(Ui::property(
                        "Анимации",
                        [Ui::column(clips.into_iter().map(Ui::label))],
                    ));
                    rows.push(Ui::hint(
                        "Клипы добавляются в Animator любого персонажа (список «Клип» в его \
                         инспекторе).",
                    ));
                }
                rows.push(Ui::hint(
                    "Перетащите модель или префаб в Сцену или Иерархию, чтобы поставить её.",
                ));
                rows.push(
                    Ui::button("Переимпортировать", "reimport")
                        .with_hint("Импортировать заново: папка модели и префаб пересоздаются"),
                );
            } else {
                rows.push(Ui::button("Импортировать", "import"));
                rows.push(Ui::hint(format!(
                    "Меши, текстуры и материалы попадут в папку рядом, модель — в {prefab}. \
                     Перетаскивание в Сцену импортирует автоматически."
                )));
            }
            Ui::component("asset/gltf", "Модель", "model", [], rows)
        }
        Some(_) if context["model"].is_object() => Ui::component(
            "asset/model",
            "Меш",
            "model",
            [],
            [
                Ui::property(
                    "Вершины",
                    [Ui::label(
                        number(context, "/model/vertices", 0.0).to_string(),
                    )],
                ),
                Ui::property(
                    "Треугольники",
                    [Ui::label(
                        number(context, "/model/triangles", 0.0).to_string(),
                    )],
                ),
            ],
        ),
        _ => Ui::column([]),
    }
}

/// Apply one field edit to a material definition.
fn apply(material: &mut Value, field: &str, value: &Value) -> PluginResult<()> {
    let float = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    match field {
        "shader" => {
            let shader = value
                .as_str()
                .filter(|shader| SHADERS.contains(shader))
                .ok_or_else(|| PluginError::invalid("unknown shader"))?;
            material["shader"] = json!(shader);
        }
        "custom_shader" | "albedo" | "normal" | "metallic_map" | "roughness_map" => {
            material[field] = json!(value.as_str().filter(|path| *path != NONE));
        }
        "tint" => {
            let channels: Vec<f64> = value
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default();
            if channels.len() != 4 {
                return Err(PluginError::invalid("tint needs four channels"));
            }
            material["tint"] = json!(channels);
        }
        "normal_strength" => material["normal_strength"] = json!(float()?),
        "metallic" => material["pbr"]["metallic"] = json!(float()?),
        "roughness" => material["pbr"]["roughness"] = json!(float()?),
        "emissive" => {
            let index = value["axis"]
                .as_u64()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("bad emission channel"))?
                as usize;
            let amount = value["value"]
                .as_f64()
                .filter(|value| value.is_finite())
                .ok_or_else(|| PluginError::invalid("expected a number"))?;
            material["pbr"]["emissive"][index] = json!(amount.max(0.0));
        }
        other => return Err(PluginError::invalid(format!("unknown action {other}"))),
    }
    Ok(())
}

impl AssetSection {
    fn event(&mut self, event: UiEvent) -> PluginResult<()> {
        if event.panel != PANEL {
            return Err(PluginError::invalid(format!("no panel {}", event.panel)));
        }
        let path = self
            .path
            .clone()
            .ok_or_else(|| PluginError::invalid("no resource is shown"))?;
        match event.action.as_str() {
            "play" => {
                host::call("project_session.preview_clip", json!({ "path": path }))?;
            }
            "stop" => {
                host::call("project_session.preview_clip", json!({ "path": null }))?;
            }
            "import" => {
                host::call("project_session.import_model", json!({ "path": path }))?;
            }
            "reimport" => {
                host::call("project_session.reimport_model", json!({ "path": path }))?;
            }
            field => {
                let context = host::call("project_session.asset", json!({ "path": path }))?;
                let mut material = context["material"].clone();
                if !material.is_object() {
                    return Err(PluginError::invalid("not a material file"));
                }
                apply(&mut material, field, &event.value)?;
                if material != context["material"] {
                    host::call(
                        "project_session.edit_material",
                        json!({"name": path, "material": material}),
                    )?;
                }
            }
        }
        Ok(())
    }
}

impl Plugin for AssetSection {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Ассет (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input
                    .get("context")
                    .filter(|context| context.is_object())
                    .cloned()
                    .unwrap_or(Value::Null);
                self.path = context["path"].as_str().map(str::to_owned);
                serde_json::to_value(panel(&context))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                self.event(parse(input)?)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(AssetSection);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn material_context() -> Value {
        json!({
            "path": "Materials/Red.amat", "kind": "material", "size": 100, "dir": false, "uses": [],
            "material": {"shader": "standard", "custom_shader": null, "albedo": null, "normal": null,
                "metallic_map": null, "roughness_map": null, "tint": [1.0, 0.0, 0.0, 1.0],
                "pbr": {"metallic": 0.0, "roughness": 0.5, "emissive": [0.0, 0.0, 0.0]},
                "normal_strength": 1.0, "normal_flip_y": false},
            "resources": ["textures/checker.ppm", "shaders/toon.wgsl"]
        })
    }

    fn show(plugin: &mut AssetSection, context: Value) -> String {
        plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": context}))
            .unwrap()
            .to_string()
    }

    #[test]
    fn shows_details_by_kind() {
        let mut plugin = AssetSection::default();
        let text = show(&mut plugin, material_context());
        assert!(text.contains("Red.amat (Material)") && text.contains("textures/checker.ppm"));
        let audio = json!({"path": "Audio/a.ogg", "kind": "audio",
            "audio": {"seconds": 1.5, "sample_rate": 48000}, "previewing": false});
        assert!(show(&mut plugin, audio).contains("1.50 с"));
        let image = json!({"path": "t.png", "kind": "image", "image": {"width": 4, "height": 2}});
        assert!(show(&mut plugin, image).contains("4 × 2 px"));
        let text = json!({"path": "notes.txt", "kind": "text"});
        assert_eq!(
            show(&mut plugin, text),
            r#"{"children":[],"type":"column"}"#
        );
        let model = json!({"path": "Models/duck.glb", "kind": "model",
            "model_file": {"prefab": "Models/duck.aprefab", "imported": false}});
        assert!(show(&mut plugin, model).contains(r#""action":"import""#));
        let broken = json!({"path": "x.amat", "kind": "material", "error": "bad json"});
        assert!(show(&mut plugin, broken).contains("bad json"));
    }

    #[test]
    fn edits_the_shown_material_file() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.asset" {
                material_context()
            } else {
                Value::Null
            })
        });
        let mut plugin = AssetSection::default();
        let send = |plugin: &mut AssetSection, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        assert!(
            send(&mut plugin, "metallic", json!(1.0)).is_err(),
            "nothing shown yet"
        );
        show(&mut plugin, material_context());
        send(&mut plugin, "metallic", json!(0.8)).unwrap();
        send(&mut plugin, "albedo", json!("textures/checker.ppm")).unwrap();
        send(&mut plugin, "emissive", json!({"axis": 1, "value": 2.0})).unwrap();
        send(&mut plugin, "roughness", json!(0.5)).unwrap();
        send(&mut plugin, "play", Value::Null).unwrap();
        assert!(send(&mut plugin, "glow", json!(1.0)).is_err());
        let calls = calls.borrow();
        let edits: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "project_session.edit_material")
            .collect();
        assert_eq!(edits.len(), 3, "an unchanged value writes nothing");
        assert_eq!(edits[0].1["name"], "Materials/Red.amat");
        assert_eq!(edits[0].1["material"]["pbr"]["metallic"], 0.8);
        assert_eq!(edits[1].1["material"]["albedo"], "textures/checker.ppm");
        assert_eq!(
            edits[2].1["material"]["pbr"]["emissive"],
            json!([0.0, 2.0, 0.0])
        );
        assert!(calls
            .iter()
            .any(|(name, input)| name == "project_session.preview_clip"
                && input["path"] == "Materials/Red.amat"));
        mock::clear();
    }
}
