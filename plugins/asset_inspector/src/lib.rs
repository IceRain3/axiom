//! A WASM provider of the Inspector's `asset_section` role: details of the
//! resource selected in the Project window. Material files (`.amat`) are
//! edited here and saved at once — every object using the file changes
//! with it (one undo step per edit). Sounds can be listened to; images and
//! meshes show their size. Data assets (`.adata`, Unity's ScriptableObject)
//! show their script's fields to edit; a script with fields can create
//! one.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "section";
const SHADERS: [&str; 4] = ["standard", "legacy", "unlit", "custom"];
const MAPS: [(&str, &str); 6] = [
    ("albedo", "Альбедо"),
    ("normal", "Нормали"),
    ("metallic_map", "Карта металличности"),
    ("roughness_map", "Карта шероховатости"),
    ("emissive_map", "Карта свечения"),
    ("occlusion_map", "Карта затенения"),
];
const NONE: &str = "—";

#[derive(Default)]
struct AssetSection {
    /// The material file the panel shows; events edit it.
    path: Option<String>,
    /// The fingers of an avatar are listed too.
    fingers: bool,
    /// The bones the lists offer, by what they are called there.
    bones: Vec<(String, String)>,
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
    for (label, key, usual) in [
        ("Повтор картинки", "tiling", 1.0),
        ("Сдвиг картинки", "offset", 0.0),
    ] {
        let pair = (0..2).map(|axis| number(definition, &format!("/{key}/{axis}"), usual));
        rows.push(Ui::property(
            label,
            [Ui::vector(pair, 0.05, key)
                .with_hint("Сколько раз картинки материала повторяются на поверхности и насколько сдвинуты, вширь и ввысь")],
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
        "Матовость",
        [Ui::slider(
            "",
            number(definition, "/matte", 0.0),
            0.0,
            1.0,
            "matte",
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

/// "move_speed" → "Move Speed".
fn nice(name: &str) -> String {
    name.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A data asset: its script's fields with the values, edited in place.
fn data_panel(context: &Value) -> Ui {
    let data = &context["data_asset"];
    if let Some(error) = data["error"].as_str() {
        return Ui::component(
            "asset/data",
            "Данные",
            "data",
            [],
            [Ui::hint(format!("Не удалось прочитать: {error}"))],
        );
    }
    let script = data["script"].as_str().unwrap_or_default();
    let script_name = script
        .rsplit('/')
        .next()
        .unwrap_or(script)
        .trim_end_matches(".rhai");
    let mut rows = vec![Ui::property("Скрипт", [Ui::label(script)])];
    for field in data["fields"].as_array().into_iter().flatten() {
        let Some(name) = field["name"].as_str() else {
            continue;
        };
        let value = &data["values"][name];
        let action = format!("data_field/{name}");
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
            "text" | "asset" | "data" => {
                Ui::text_input("", value.as_str().unwrap_or_default(), &action)
            }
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
            _ => Ui::hint("— объекты сцены в данных не хранятся —"),
        };
        rows.push(Ui::property(nice(name), [widget]));
    }
    rows.push(Ui::hint(format!(
        "Ассет данных: значения полей {script_name} в файле. Скрипты получают их через поле data(\"{script_name}\") как карту: ctx.fields.<поле>.<имя>."
    )));
    let mut menu = Vec::new();
    if data["set"].as_array().is_some_and(|set| !set.is_empty()) {
        menu.push(MenuItem::new("Сбросить поля", "data_reset", false));
    }
    Ui::component(
        "asset/data",
        format!(
            "{} ({script_name})",
            file_name(context["path"].as_str().unwrap_or_default())
        ),
        "data",
        menu,
        rows,
    )
}

const KINDS: [(&str, &str); 3] = [
    ("humanoid", "Гуманоид"),
    ("generic", "Обычный"),
    ("none", "Нет"),
];

/// A part of the body in words: "L.upper_arm".
fn part_name(part: &str) -> String {
    let (side, name) = match part.split_once('.') {
        Some(("L", name)) => (" (Л)", name),
        Some((_, name)) => (" (П)", name),
        None => ("", part),
    };
    let finger = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let word = match finger {
        "hips" => "Таз",
        "neck" => "Шея",
        "head" => "Голова",
        "shoulder" => "Ключица",
        "upper_arm" => "Плечо",
        "lower_arm" => "Предплечье",
        "hand" => "Кисть",
        "upper_leg" => "Бедро",
        "lower_leg" => "Голень",
        "foot" => "Ступня",
        "toes" => "Носок",
        "thumb" => "Большой палец",
        "index" => "Указательный",
        "middle" => "Средний",
        "ring" => "Безымянный",
        "little" => "Мизинец",
        other => other,
    };
    let number = &name[finger.len()..];
    let space = if number.is_empty() { "" } else { " " };
    format!("{word}{space}{number}{side}")
}

fn is_finger(part: &str) -> bool {
    part.ends_with(|c: char| c.is_ascii_digit())
}

/// What the lists call the bones, with their paths: the name, and the path
/// too where several have it.
fn bone_labels(avatar: &Value) -> Vec<(String, String)> {
    let bones = avatar["bones"].as_array().into_iter().flatten();
    let paths: Vec<&str> = bones.filter_map(Value::as_str).collect();
    let mut counts = std::collections::BTreeMap::new();
    for path in &paths {
        *counts.entry(file_name(path)).or_insert(0) += 1;
    }
    let label = |path: &str| match counts[file_name(path)] {
        1 => file_name(path).to_owned(),
        _ => format!("{} — {path}", file_name(path)),
    };
    paths
        .iter()
        .map(|path| (label(path), path.to_string()))
        .collect()
}

/// The skeleton of a model: its type and which bone is which part.
fn avatar_panel(avatar: &Value, fingers: bool) -> Ui {
    let mut rows = Vec::new();
    if let Some(error) = avatar["error"].as_str() {
        rows.push(Ui::hint(format!("Не удалось прочитать: {error}")));
    } else {
        let kind = avatar["kind"].as_str().unwrap_or_default();
        let shown = KINDS.iter().find(|(name, _)| *name == kind);
        rows.push(Ui::property(
            "Тип",
            [Ui::select(
                "",
                shown.map_or(kind, |(_, label)| label),
                KINDS.iter().map(|(_, label)| label.to_string()),
                "avatar_kind",
            )],
        ));
        rows.push(Ui::hint(match kind {
            "humanoid" => "Клипы других людей переносятся на эти кости, ступни остаются на полу.",
            _ => "Клипы играют как есть, со всеми сдвигами костей, без переноса.",
        }));
        if kind == "humanoid" {
            let missing = avatar["missing"].as_array().into_iter().flatten();
            let missing: Vec<String> = missing.filter_map(Value::as_str).map(part_name).collect();
            if !missing.is_empty() {
                rows.push(Ui::hint(format!(
                    "⚠ Не найдены обязательные кости: {}. Пока их нет, клипы играют без переноса.",
                    missing.join(", ")
                )));
            }
            let known = bone_labels(avatar);
            let labels = known.iter().map(|(label, _)| label.clone());
            let bones: Vec<String> = [NONE.to_owned()].into_iter().chain(labels).collect();
            for entry in avatar["parts"].as_array().into_iter().flatten() {
                let part = entry["part"].as_str().unwrap_or_default();
                if is_finger(part) && !fingers {
                    continue;
                }
                let bone = entry["bone"].as_str();
                let shown = known.iter().find(|(_, path)| Some(path.as_str()) == bone);
                let needed = bone.is_none() && entry["required"].as_bool().unwrap_or(false);
                let mark = if needed { "⚠ " } else { "" };
                rows.push(Ui::property(
                    format!("{mark}{}", part_name(part)),
                    [Ui::select(
                        "",
                        shown.map_or(NONE, |(label, _)| label),
                        bones.clone(),
                        &format!("avatar_part/{part}"),
                    )],
                ));
            }
            rows.push(Ui::button(
                if fingers {
                    "Скрыть пальцы"
                } else {
                    "Показать пальцы"
                },
                "avatar_fingers",
            ));
            rows.push(
                Ui::button("Определить заново", "avatar_detect")
                    .with_hint("Найти части тела по именам костей; ручные замены пропадут"),
            );
        }
    }
    Ui::component("asset/avatar", "Аватар", "animator", [], rows)
}

fn panel(context: &Value, fingers: bool) -> Ui {
    if context["kind"] == "controller" {
        return Ui::column([
            Ui::label(context["path"].as_str().unwrap_or_default()),
            Ui::button("Открыть граф", "open_graph"),
        ]);
    }
    if context["kind"] == "avatar" && context["avatar"].is_object() {
        return avatar_panel(&context["avatar"], fingers);
    }
    if let Some(error) = context["error"].as_str() {
        return Ui::hint(format!("Не удалось прочитать: {error}"));
    }
    if context["data_asset"].is_object() {
        return data_panel(context);
    }
    match context["kind"].as_str() {
        Some("script") if context["script_fields"].as_u64().unwrap_or(0) > 0 => Ui::component(
            "asset/script",
            "Скрипт",
            "script",
            [],
            [
                Ui::property(
                    "Поля",
                    [Ui::label(
                        context["script_fields"].as_u64().unwrap_or(0).to_string(),
                    )],
                ),
                Ui::button("Создать ассет данных", "create_data")
                    .with_hint("Файл .adata с полями этого скрипта (как ScriptableObject в Unity)"),
            ],
        ),
        Some("material") if context["material"].is_object() => material_panel(context),
        Some("prefab") => Ui::component(
            "asset/prefab",
            "Префаб",
            "prefab",
            [],
            [
                Ui::button("Открыть", "open_prefab")
                    .with_hint("Открыть префаб: правка подействует на все его экземпляры"),
                Ui::hint("Перетащите префаб в Сцену или Иерархию, чтобы поставить его."),
            ],
        ),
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
                        "Клипы добавляются любому персонажу (список «Клип» в его \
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
            let avatar = &context["avatar"];
            let imported = model["imported"].as_bool().unwrap_or(false);
            rows.extend(import_rows(&context["import"], imported));
            if imported && !avatar.is_object() {
                rows.push(Ui::button("Создать аватар", "avatar_detect").with_hint(
                    "Тип скелета и поза покоя, чтобы переносить клипы с других моделей",
                ));
            }
            let model = Ui::component("asset/gltf", "Модель", "model", [], rows);
            if avatar.is_object() {
                Ui::column([model, avatar_panel(avatar, fingers)])
            } else {
                model
            }
        }
        Some("model") if context["unsupported"] == true => Ui::component(
            "asset/gltf",
            "Модель",
            "model",
            [],
            [Ui::hint("Не поддерживается, сохраните как FBX или glTF.")],
        ),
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

/// Whether the clips of a model repeat.
const CLIPS: [(&str, &str); 3] = [
    ("animator", "Как у аниматора"),
    ("repeat", "Да"),
    ("once", "Нет"),
];
const NORMALS: [(&str, &str); 2] = [("file", "Из файла"), ("computed", "Рассчитать")];

/// The import settings of a model.
fn import_rows(import: &Value, imported: bool) -> Vec<Ui> {
    let settings = &import["settings"];
    if !settings.is_object() {
        return Vec::new();
    }
    let on = |key: &str| settings[key].as_bool().unwrap_or(false);
    let toggle = |label: &str, key: &str| {
        let action = format!("import_set/{key}");
        Ui::property(label, [Ui::checkbox("", on(key), &action)])
    };
    let current = NORMALS.iter().find(|(key, _)| settings["normals"] == *key);
    let current = current.map_or(NORMALS[0].1, |(_, label)| label);
    let options = NORMALS.map(|(_, label)| label.to_owned());
    let clips = CLIPS.iter().find(|(key, _)| settings["clips"] == *key);
    let clips = clips.map_or(CLIPS[0].1, |(_, label)| label);
    let mut rows = vec![
        Ui::property(
            "Масштаб",
            [Ui::number(
                "",
                number(settings, "/scale", 1.0),
                0.01,
                "import_set/scale",
            )],
        ),
        Ui::property(
            "Нормали",
            [Ui::select("", current, options, "import_set/normals")],
        ),
        toggle("Коллайдер меша", "mesh_collider"),
        toggle("Анимации", "animations"),
        Ui::property(
            "Повтор клипов",
            [Ui::select(
                "",
                clips,
                CLIPS.map(|(_, label)| label.to_owned()),
                "import_set/clips",
            )],
        ),
        toggle("Материалы", "materials"),
    ];
    if let Some(error) = import["error"].as_str() {
        rows.push(Ui::hint(format!("⚠ {error}")));
    } else if imported && import["pending"] == true {
        rows.push(Ui::hint(
            "Настройки изменены: нажмите «Переимпортировать», чтобы применить их.",
        ));
    }
    rows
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
        "custom_shader" | "albedo" | "normal" | "metallic_map" | "roughness_map"
        | "emissive_map" | "occlusion_map" => {
            material[field] = json!(value.as_str().filter(|path| *path != NONE));
            if field == "emissive_map" && !material[field].is_null() {
                light_up(material);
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
            material["tint"] = json!(channels);
        }
        "tiling" => set_pair(material, field, 1.0, value)?,
        "offset" => set_pair(material, field, 0.0, value)?,
        "normal_strength" => material["normal_strength"] = json!(float()?),
        "metallic" => material["pbr"]["metallic"] = json!(float()?),
        "roughness" => material["pbr"]["roughness"] = json!(float()?),
        "matte" => material["matte"] = json!(float()?.clamp(0.0, 1.0)),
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

fn edit_avatar(input: Value) -> PluginResult {
    host::call("project_session.edit_avatar", input)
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
            "open_graph" => {
                host::call(
                    "project_session.open_animator_graph",
                    json!({ "path": path }),
                )?;
            }
            "open_prefab" => {
                host::call("project_session.open_prefab", json!({ "path": path }))?;
            }
            "import" => {
                host::call("project_session.import_model", json!({ "path": path }))?;
            }
            "reimport" => {
                host::call("project_session.reimport_model", json!({ "path": path }))?;
            }
            field if field.starts_with("import_set/") => {
                let key = &field["import_set/".len()..];
                let context = host::call("project_session.asset", json!({ "path": path }))?;
                let mut settings = context["import"]["settings"].clone();
                settings[key] = match key {
                    "normals" => {
                        let known = NORMALS.iter().find(|(_, label)| event.value == *label);
                        let known = known.ok_or_else(|| PluginError::invalid("unknown normals"))?;
                        json!(known.0)
                    }
                    "clips" => {
                        let known = CLIPS.iter().find(|(_, label)| event.value == *label);
                        let known = known.ok_or_else(|| PluginError::invalid("unknown choice"))?;
                        json!(known.0)
                    }
                    "scale" | "mesh_collider" | "animations" | "materials" => event.value.clone(),
                    other => return Err(PluginError::invalid(format!("no setting {other}"))),
                };
                host::call(
                    "project_session.set_import_settings",
                    json!({"path": path, "settings": settings}),
                )?;
            }
            "avatar_fingers" => self.fingers = !self.fingers,
            "avatar_detect" => {
                edit_avatar(json!({"path": path, "detect": true}))?;
            }
            "avatar_kind" => {
                let kind = KINDS.iter().find(|(_, label)| event.value == *label);
                let (kind, _) = kind.ok_or_else(|| PluginError::invalid("unknown type"))?;
                edit_avatar(json!({"path": path, "kind": kind}))?;
            }
            field if field.starts_with("avatar_part/") => {
                let part = &field["avatar_part/".len()..];
                let bone = match event.value.as_str().filter(|bone| *bone != NONE) {
                    Some(label) => {
                        let known = self.bones.iter().find(|(known, _)| known == label);
                        let known = known.map(|(_, path)| path);
                        Some(
                            known
                                .ok_or_else(|| PluginError::invalid(format!("no bone {label}")))?,
                        )
                    }
                    None => None,
                };
                edit_avatar(json!({"path": path, "part": part, "bone": bone}))?;
            }
            "create_data" => {
                host::call(
                    "project_session.create_data_asset",
                    json!({ "script": path }),
                )?;
            }
            "data_reset" => {
                let context = host::call("project_session.asset", json!({ "path": path }))?;
                for name in context["data_asset"]["set"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    host::call(
                        "project_session.set_data_field",
                        json!({"path": path, "name": name, "value": null}),
                    )?;
                }
            }
            field if field.starts_with("data_field/") => {
                let name = &field["data_field/".len()..];
                let context = host::call("project_session.asset", json!({ "path": path }))?;
                let data = &context["data_asset"];
                let kind = data["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|spec| spec["name"] == name)
                    .and_then(|spec| spec["kind"].as_str())
                    .ok_or_else(|| PluginError::invalid(format!("no field {name}")))?;
                let value = match kind {
                    "vector" => {
                        let mut vector = data["values"][name].clone();
                        let axis = event.value["axis"].as_u64().unwrap_or(0) as usize;
                        let new = event.value["value"]
                            .as_f64()
                            .ok_or_else(|| PluginError::invalid("expected a number"))?;
                        match vector.as_array_mut().and_then(|items| items.get_mut(axis)) {
                            Some(item) => *item = json!(new),
                            None => return Err(PluginError::invalid("bad axis")),
                        }
                        vector
                    }
                    "integer" => json!(event
                        .value
                        .as_f64()
                        .ok_or_else(|| PluginError::invalid("expected a number"))?
                        .round() as i64),
                    _ => event.value.clone(),
                };
                host::call(
                    "project_session.set_data_field",
                    json!({"path": path, "name": name, "value": value}),
                )?;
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
                self.bones = bone_labels(&context["avatar"]);
                self.path = context["path"].as_str().map(str::to_owned);
                serde_json::to_value(panel(&context, self.fingers))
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
    fn import_settings_are_shown_and_sent() {
        let context = json!({"path": "Models/duck.glb", "kind": "model",
            "model_file": {"prefab": "Models/duck.aprefab", "imported": true},
            "import": {"pending": true, "settings": {"scale": 1.0, "normals": "file",
                "mesh_collider": false, "animations": true, "clips": "animator", "materials": true}}});
        let mut plugin = AssetSection::default();
        let text = show(&mut plugin, context.clone());
        assert!(text.contains("Масштаб") && text.contains("Переимпортировать"));
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = sent.clone();
        mock::install(move |name, input| match name {
            "project_session.asset" => Ok(context.clone()),
            _ => {
                log.borrow_mut().push((name.to_owned(), input.clone()));
                Ok(Value::Null)
            }
        });
        let mut send = |action: &str, value: Value| {
            let event = json!({"panel": PANEL, "action": action, "value": value});
            plugin.invoke("ui_event", event)
        };
        send("import_set/normals", json!("Рассчитать")).unwrap();
        send("import_set/scale", json!(0.01)).unwrap();
        assert!(send("import_set/normals", json!("Как-нибудь")).is_err());
        assert!(send("import_set/path", json!("x")).is_err());
        mock::clear();
        let sent = sent.borrow();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].0, "project_session.set_import_settings");
        assert_eq!(sent[0].1["settings"]["normals"], "computed");
        assert_eq!(sent[1].1["settings"]["scale"], 0.01);
        assert_eq!(sent[1].1["settings"]["animations"], true);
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
        send(&mut plugin, "matte", json!(0.4)).unwrap();
        send(&mut plugin, "play", Value::Null).unwrap();
        assert!(send(&mut plugin, "glow", json!(1.0)).is_err());
        let calls = calls.borrow();
        let edits: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "project_session.edit_material")
            .collect();
        assert_eq!(edits.len(), 4, "an unchanged value writes nothing");
        assert_eq!(edits[3].1["material"]["matte"], json!(0.4_f64));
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

    #[test]
    fn avatars_are_shown_and_edited() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(Value::Null)
        });
        let context = |kind: &str| {
            json!({"path": "Models/Hero.fbx", "kind": "model",
            "model_file": {"prefab": "Models/Hero.aprefab", "imported": true, "clips": []},
            "avatar": {"path": "Models/Hero/avatar.aavatar", "kind": kind,
                "parts": [{"part": "hips", "bone": "Rig/Pelvis", "required": true},
                    {"part": "L.foot", "bone": null, "required": false},
                    {"part": "R.upper_arm", "bone": null, "required": true},
                    {"part": "L.index1", "bone": null, "required": false}],
                "missing": ["R.upper_arm"],
                "bones": ["Rig", "Rig/Pelvis", "Rig/A/End", "Rig/B/End"]}})
        };
        let mut plugin = AssetSection::default();
        let send = |plugin: &mut AssetSection, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        let ui = show(&mut plugin, context("humanoid"));
        for part in [
            "Гуманоид",
            "Таз",
            "\"Pelvis\"",
            "End — Rig/B/End",
            "⚠ Плечо (П)",
            "Ступня (Л)",
            "avatar_detect",
        ] {
            assert!(ui.contains(part), "{part}");
        }
        assert!(!ui.contains("Указательный"));
        send(&mut plugin, "avatar_fingers", Value::Null).unwrap();
        assert!(show(&mut plugin, context("humanoid")).contains("Указательный 1 (Л)"));
        let ui = show(&mut plugin, context("generic"));
        assert!(ui.contains("без переноса") && !ui.contains("avatar_part"));
        send(&mut plugin, "avatar_kind", json!("Обычный")).unwrap();
        assert!(send(&mut plugin, "avatar_kind", json!("Дракон")).is_err());
        send(&mut plugin, "avatar_part/L.foot", json!("End — Rig/B/End")).unwrap();
        assert!(send(&mut plugin, "avatar_part/L.foot", json!("Nobody")).is_err());
        send(&mut plugin, "avatar_part/L.foot", json!(NONE)).unwrap();
        send(&mut plugin, "avatar_detect", Value::Null).unwrap();
        let path = "Models/Hero.fbx";
        let inputs: Vec<Value> = calls
            .borrow()
            .iter()
            .map(|(_, input)| input.clone())
            .collect();
        assert_eq!(
            inputs,
            [
                json!({"path": path, "kind": "generic"}),
                json!({"path": path, "part": "L.foot", "bone": "Rig/B/End"}),
                json!({"path": path, "part": "L.foot", "bone": null}),
                json!({"path": path, "detect": true}),
            ]
        );
        assert!(calls
            .borrow()
            .iter()
            .all(|(name, _)| name == "project_session.edit_avatar"));
        // The file itself, and a model imported before there were avatars.
        let mut file = context("humanoid");
        file["kind"] = json!("avatar");
        file["model_file"] = Value::Null;
        assert!(show(&mut plugin, file).contains("avatar_part/hips"));
        let mut old = context("humanoid");
        old["avatar"] = Value::Null;
        assert!(show(&mut plugin, old).contains("Создать аватар"));
        mock::clear();
    }

    #[test]
    fn data_assets_are_edited_and_scripts_make_them() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        let data_context = json!({"path": "Data/Goblin.adata", "kind": "data", "size": 10, "dir": false, "uses": [],
            "data_asset": {"script": "Scripts/Stats.rhai", "set": ["hp"],
                "fields": [{"name": "hp", "kind": "integer", "default": 10},
                           {"name": "move_speed", "kind": "number", "default": 2.0},
                           {"name": "offset", "kind": "vector", "default": [0.0, 0.0, 0.0]}],
                "values": {"hp": 30, "move_speed": 2.0, "offset": [0.0, 1.0, 0.0]}}});
        let shown = data_context.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.asset" {
                shown.clone()
            } else {
                Value::Null
            })
        });
        let mut plugin = AssetSection::default();
        let text = show(&mut plugin, data_context);
        assert!(
            text.contains("Move Speed")
                && text.contains("data_field/hp")
                && text.contains("Goblin.adata (Stats)")
        );
        for (action, value) in [
            ("data_field/hp", json!(41.6)),
            ("data_field/offset", json!({"axis": 2, "value": 5.0})),
            ("data_reset", Value::Null),
        ] {
            plugin
                .invoke(
                    "ui_event",
                    json!({"panel": PANEL, "action": action, "value": value}),
                )
                .unwrap();
        }
        let writes: Vec<Value> = calls
            .borrow()
            .iter()
            .filter(|(name, _)| name == "project_session.set_data_field")
            .map(|(_, input)| input.clone())
            .collect();
        assert_eq!(
            writes[0],
            json!({"path": "Data/Goblin.adata", "name": "hp", "value": 42})
        );
        assert_eq!(writes[1]["value"], json!([0.0, 1.0, 5.0]));
        assert_eq!(
            writes[2],
            json!({"path": "Data/Goblin.adata", "name": "hp", "value": null})
        );
        // A script with fields offers a data asset.
        let script = json!({"path": "Scripts/Stats.rhai", "kind": "script", "size": 10, "dir": false, "uses": [], "script_fields": 3});
        assert!(show(&mut plugin, script).contains("create_data"));
        plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "create_data", "value": null}),
            )
            .unwrap();
        assert!(calls
            .borrow()
            .iter()
            .any(|(name, input)| name == "project_session.create_data_asset"
                && input["script"] == "Scripts/Stats.rhai"));
        mock::clear();
    }
}
