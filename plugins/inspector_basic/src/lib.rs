//! A WASM provider of the editor's `inspector_view` role: name and transform
//! of the selected object, or the selected file. Components (camera,
//! collider, script, material) are drawn below by the section plugins.
//! Every edit goes through `project_session.*` commands.
use axiom_plugin_sdk::prelude::*;

const PANEL: &str = "inspector";

#[derive(Default)]
struct Inspector {
    /// Unity's «Constrain Proportions»: editing one scale axis scales the
    /// others by the same factor.
    lock_scale: bool,
}

/// Pages of Add Component, in Unity's order. Other plugins add components
/// to them with menu entries in "Компонент/<page>".
const GROUPS: [&str; 16] = [
    "Аудио",
    "Эффекты",
    "События",
    "Ввод",
    "Макет",
    "Меш",
    "Разное",
    "Навигация",
    "Физика",
    "Playables",
    "Рендеринг",
    "Скрипты",
    "Tilemap",
    "UI",
    "UI Toolkit",
    "Видео",
];

const ACTIVE_HINT: &str =
    "Объект в игре. Выключенный ждёт со всеми детьми, пока скрипт не включит его: other.active = true";
const TAG_HINT: &str = "По тегу объекты находят скрипты: ctx.find_tag(\"enemy\")";
const LOCK_HINT: &str = "Сохранять пропорции: менять X, Y и Z вместе";

fn number(value: &Value, pointer: &str) -> f64 {
    value
        .pointer(pointer)
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

/// An object's scale per axis (one number in older contexts is uniform).
fn scale_of(transform: &Value) -> [f64; 3] {
    match &transform["scale"] {
        Value::Array(axes) => {
            let axis = |index: usize| axes.get(index).and_then(Value::as_f64).unwrap_or(1.0);
            [axis(0), axis(1), axis(2)]
        }
        other => [other.as_f64().unwrap_or(1.0); 3],
    }
}

/// A scale axis within 0.001..1000 in magnitude, keeping its sign (a
/// negative scale mirrors, as in Unity).
fn clamp_scale(value: f64) -> f64 {
    let magnitude = value.abs().clamp(0.001, 1000.0);
    if value < 0.0 {
        -magnitude
    } else {
        magnitude
    }
}

/// Set one scale axis to `value`; with `lock` the other axes change by the
/// same factor (as Unity does with Constrain Proportions).
fn scaled(scale: [f64; 3], axis: usize, value: f64, lock: bool) -> [f64; 3] {
    let value = clamp_scale(value);
    if !lock {
        let mut scale = scale;
        scale[axis] = value;
        return scale;
    }
    let factor = value / clamp_scale(scale[axis]);
    let mut result = scale.map(|axis| clamp_scale(axis * factor));
    result[axis] = value;
    result
}

/// `{axis, value}` of a vector edit.
fn axis_value(value: &Value) -> PluginResult<(usize, f64)> {
    let axis = value["axis"]
        .as_u64()
        .filter(|axis| *axis < 3)
        .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))? as usize;
    let number = value["value"]
        .as_f64()
        .filter(|number| number.is_finite())
        .ok_or_else(|| PluginError::invalid("expected a number"))?;
    Ok((axis, number))
}

fn object_panel(object: &Value, lock: bool) -> Vec<Ui> {
    let id = object["id"].as_u64().unwrap_or(0);
    let name = object["name"].as_str().unwrap_or_default();
    let light = object
        .pointer("/light/settings/kind")
        .and_then(Value::as_str)
        .map(|kind| format!("{kind}_light"));
    let icon = match &light {
        Some(light) => light.as_str(),
        None if object["camera"].is_object() => "camera",
        None if object["audio"].is_object() && object["asset"].is_null() => "speaker",
        None if object["particles"].is_object() && object["asset"].is_null() => "particles",
        None if object["animator"].is_object() && object["asset"].is_null() => "animator",
        None => "object",
    };
    let vector = |field: &str, degrees: bool| -> Vec<f64> {
        (0..3)
            .map(|axis| {
                let value = number(object, &format!("/transform/{field}/{axis}"));
                if degrees {
                    value.to_degrees()
                } else {
                    value
                }
            })
            .collect()
    };
    let mut children = vec![
        Ui::property(
            "",
            [
                Ui::checkbox(
                    ACTIVE_HINT,
                    object["active"].as_bool().unwrap_or(true),
                    &format!("active/{id}"),
                ),
                Ui::icon(icon),
                Ui::text_input("", name, &format!("rename/{id}")),
                Ui::menu(
                    "⋮",
                    [MenuItem::new(
                        "Удалить объект…",
                        &format!("delete/{id}"),
                        false,
                    )],
                ),
            ],
        ),
        Ui::property(
            "Тег",
            [Ui::text_input(
                "Без тега",
                object["tag"].as_str().unwrap_or_default(),
                &format!("tag/{id}"),
            )
            .with_hint(TAG_HINT)],
        ),
        Ui::component(
            &format!("transform/{id}"),
            "Transform",
            "transform",
            [MenuItem::new("Сбросить", &format!("reset/{id}"), false)],
            [
                Ui::property(
                    "Позиция",
                    [Ui::vector(
                        vector("translation", false),
                        0.05,
                        &format!("translation/{id}"),
                    )],
                ),
                Ui::property(
                    "Поворот",
                    [Ui::vector(
                        vector("rotation", true),
                        1.0,
                        &format!("rotation/{id}"),
                    )],
                ),
                Ui::property(
                    "Масштаб",
                    [
                        Ui::checkbox(LOCK_HINT, lock, "lock_scale"),
                        Ui::vector(scale_of(&object["transform"]), 0.01, &format!("scale/{id}")),
                    ],
                ),
            ],
        ),
        Ui::slot("inspector.components"),
        Ui::separator(),
        Ui::component_menu("Добавить компонент", GROUPS, add_items(object)),
    ];
    if let (true, None, Some(reason)) = (
        object["collider"].is_null(),
        light,
        object["collider_add_blocked"].as_str(),
    ) {
        children.push(Ui::hint(format!("Коллайдер: {reason}")));
    }
    children
}

/// Components that can be added to the object now.
fn add_items(object: &Value) -> Vec<MenuItem> {
    let id = object["id"].as_u64().unwrap_or(0);
    let mut items = Vec::new();
    // Colliders, Rigidbody and the other physics components come from
    // their own plugins (group "Физика").
    items.extend(script_items(object));
    // An object may have several of these (each its own section).
    items.push(
        MenuItem::new("Audio Source", &format!("add/{id}/audio"), false)
            .group("Аудио")
            .icon("speaker"),
    );
    items.push(
        MenuItem::new("Particle System", &format!("add/{id}/particles"), false)
            .group("Эффекты")
            .icon("particles"),
    );
    if object["animator"].is_null() {
        items.push(
            MenuItem::new("Animator", &format!("add/{id}/animator"), false)
                .group("Разное")
                .icon("animator"),
        );
    }
    let mesh = object["asset"].is_string() && object["camera"].is_null();
    if mesh && object["material"].is_null() {
        items.push(
            MenuItem::new(
                "Материал (новый файл)",
                &format!("add/{id}/material"),
                false,
            )
            .group("Меш")
            .icon("material"),
        );
        for name in object["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(32)
        {
            items.push(
                MenuItem::new(
                    format!("Материал: {name}"),
                    &format!("assign/{id}/{name}"),
                    false,
                )
                .group("Меш")
                .icon("material"),
            );
        }
    }
    items
}

/// Add Component's scripts: **Новый скрипт…** (asks for a name, like
/// Unity's New Script; also at the end of the category list) and the
/// project's scripts on the Скрипты page: the starred ones, the last ones
/// added, then all of them under their folders or by how many objects use
/// each. An object may hold any number of scripts (the
/// same one several times too), like MonoBehaviours.
fn script_items(object: &Value) -> Vec<MenuItem> {
    let id = object["id"].as_u64().unwrap_or(0);
    let blocked = object["script_add_blocked"].as_str().map(script_reason);
    if let Some(reason) = blocked {
        return vec![MenuItem::new(reason, "blocked_script", false)
            .group("Скрипты")
            .disabled(true)];
    }
    let suggested = base_name(object["name"].as_str().unwrap_or_default());
    let mut items: Vec<MenuItem> = ["", "Скрипты"]
        .into_iter()
        .map(|group| {
            MenuItem::new("Новый скрипт…", &format!("new_script/{id}"), false)
                .group(group)
                .icon("script")
                .prompt(&suggested)
        })
        .collect();
    let mut files: Vec<&Value> = object["script_files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| file["path"].is_string())
        .take(MAX_LISTED_SCRIPTS)
        .collect();
    let by_usage = object["script_sort"] == "usage";
    if files.len() > 1 {
        items.push(
            MenuItem::new(
                "Сортировка",
                &format!("script_sort/{}", if by_usage { "folder" } else { "usage" }),
                false,
            )
            .group("Скрипты")
            .order(1)
            .note(if by_usage {
                "по использованию"
            } else {
                "по папкам"
            })
            .option(),
        );
    }
    // Starred scripts by name, then the last ones added, newest first
    // (a script is not listed in both).
    for file in &files {
        if file["favorite"] == true {
            items.push(script_item(id, file).section("Избранное").order(2));
        } else if let Some(place) = file["recent"].as_u64() {
            let order = 3 + place.min(90) as u32;
            items.push(script_item(id, file).section("Недавние").order(order));
        }
    }
    if by_usage {
        files.sort_by_key(|file| std::cmp::Reverse(file["users"].as_u64().unwrap_or(0)));
        let mut order = LIST_ORDER;
        for (index, file) in files.iter().enumerate() {
            // Equal counts share a place, so the menu sorts them by name.
            if index > 0 && files[index - 1]["users"] != file["users"] {
                order += 1;
            }
            items.push(
                script_item(id, file)
                    .section("По использованию")
                    .order(order),
            );
        }
    } else {
        for file in files {
            let item = script_item(id, file);
            let folder = item.hint.clone();
            items.push(item.section(&folder).order(LIST_ORDER));
        }
    }
    items
}

/// Scripts Add Component lists (a starred or recent one is listed twice).
const MAX_LISTED_SCRIPTS: usize = 500;
/// Where the list of all scripts starts, after the blocks above it.
const LIST_ORDER: u32 = 100;

/// One script of the menu: its name, folder (hint), use count and star.
fn script_item(id: u64, file: &Value) -> MenuItem {
    let path = file["path"].as_str().unwrap_or_default();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("Assets", path));
    let users = file["users"].as_u64().unwrap_or(0);
    MenuItem::new(
        name.strip_suffix(".rhai").unwrap_or(name),
        &format!("attach/{id}/{path}"),
        false,
    )
    .group("Скрипты")
    .icon("script")
    .hint(folder)
    .star(file["favorite"] == true, format!("script_favorite/{path}"))
    .note(if users > 0 {
        format!("×{users}")
    } else {
        String::new()
    })
}

/// Why a script cannot be added, in the Inspector's language.
fn script_reason(reason: &str) -> &str {
    match reason {
        "The object holds the most scripts it can." => "На объекте уже 32 скрипта",
        "Convert legacy Game Rules first." => "Сначала преобразуйте старые игровые правила",
        "Scripts cannot be attached to cameras yet." => "К камере скрипт пока не добавить",
        other => other,
    }
}

/// A script name typed into Новый скрипт…: letters, digits, _ and -.
fn new_script_name(value: &Value, object: &Value) -> PluginResult<String> {
    let name = value
        .as_str()
        .ok_or_else(|| PluginError::invalid("expected a script name"))?
        .trim();
    let name = name.strip_suffix(".rhai").unwrap_or(name);
    if name.is_empty()
        || name.chars().count() > 64
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        return Err(PluginError::invalid(
            "Имя скрипта: буквы, цифры, _ и - (до 64 символов)",
        ));
    }
    let path = format!("Scripts/{name}.rhai");
    let taken = object["script_files"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|file| {
            file["path"]
                .as_str()
                .is_some_and(|known| known.eq_ignore_ascii_case(&path))
        });
    if taken {
        return Err(PluginError::invalid(format!(
            "{path} уже есть: выберите его в Скрипты"
        )));
    }
    Ok(name.to_owned())
}

/// A file name for a new script or material from the object's name.
fn base_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('_');
    if cleaned.is_empty() {
        "Behaviour".into()
    } else {
        cleaned.to_owned()
    }
}

/// Try `name`, `name1`, `name2`… until the host accepts one.
fn with_free_name(
    name: &str,
    mut create: impl FnMut(&str) -> PluginResult<Value>,
) -> PluginResult<()> {
    let mut last = None;
    for attempt in 0..8 {
        let candidate = if attempt == 0 {
            name.to_owned()
        } else {
            format!("{name}{attempt}")
        };
        match create(&candidate) {
            Ok(_) => return Ok(()),
            Err(error) if error.to_string().contains("exist") => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| PluginError::invalid("no free name")))
}

/// Several selected objects: their shared transform (differing values
/// show "—"; an edit sets that value on all of them), the components all
/// of them have, and components that can be added to all.
fn multi_panel(object: &Value, multi: &Value, lock: bool) -> Vec<Ui> {
    let objects = multi["objects"].as_array().cloned().unwrap_or_default();
    let count = multi["count"]
        .as_u64()
        .map_or(objects.len(), |count| count as usize);
    // Of very many objects only some are listed; the editor compared all.
    let compared = &multi["mixed"];
    let names: Vec<&str> = objects
        .iter()
        .filter_map(|object| object["name"].as_str())
        .take(6)
        .collect();
    let mut list = names.join(", ");
    if count > names.len() {
        list.push_str(", …");
    }
    let column = |field: &str, axis: Option<usize>| -> (f64, bool) {
        let pointer = match axis {
            Some(axis) => format!("/transform/{field}/{axis}"),
            None => format!("/transform/{field}"),
        };
        let values: Vec<f64> = objects
            .iter()
            .map(|object| number(object, &pointer))
            .collect();
        let first = values.first().copied().unwrap_or(0.0);
        let differs = values.iter().any(|value| (value - first).abs() > 1e-6);
        let mixed = compared[field][axis.unwrap_or(0)]
            .as_bool()
            .unwrap_or(differs);
        let primary = number(object, &pointer);
        (primary, mixed)
    };
    let vector = |field: &str, degrees: bool, speed: f64, action: &str| {
        let axes: Vec<(f64, bool)> = (0..3).map(|axis| column(field, Some(axis))).collect();
        Ui::vector(
            axes.iter().map(
                |(value, _)| {
                    if degrees {
                        value.to_degrees()
                    } else {
                        *value
                    }
                },
            ),
            speed,
            action,
        )
        .mixed(axes.iter().map(|(_, mixed)| *mixed))
    };
    vec![
        Ui::property(
            "",
            [
                Ui::icon("object"),
                Ui::label(format!("{count} {}", objects_word(count))),
            ],
        ),
        Ui::hint(list),
        Ui::component(
            "transform/multi",
            "Transform",
            "transform",
            [MenuItem::new("Сбросить у всех", "m_reset", false)],
            [
                Ui::property(
                    "Позиция",
                    [vector("translation", false, 0.05, "m_translation")],
                ),
                Ui::property("Поворот", [vector("rotation", true, 1.0, "m_rotation")]),
                Ui::property(
                    "Масштаб",
                    [
                        Ui::checkbox(LOCK_HINT, lock, "lock_scale"),
                        vector("scale", false, 0.01, "m_scale"),
                    ],
                ),
            ],
        ),
        Ui::slot("inspector.components"),
        Ui::separator(),
        Ui::component_menu("Добавить компонент всем", GROUPS, multi_add_items(object)),
        Ui::hint("Показаны компоненты, которые есть у всех выбранных объектов; изменения применяются ко всем."),
    ]
}

fn objects_word(count: usize) -> &'static str {
    match (count % 10, count % 100) {
        (1, n) if n != 11 => "объект",
        (2..=4, n) if !(12..=14).contains(&n) => "объекта",
        _ => "объектов",
    }
}

/// Components that can be added to every selected object at once.
fn multi_add_items(object: &Value) -> Vec<MenuItem> {
    let mut items = vec![
        MenuItem::new("Audio Source", "m_add/audio", false)
            .group("Аудио")
            .icon("speaker"),
        MenuItem::new("Particle System", "m_add/particles", false)
            .group("Эффекты")
            .icon("particles"),
        MenuItem::new("Animator", "m_add/animator", false)
            .group("Разное")
            .icon("animator"),
    ];
    for name in object["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(32)
    {
        items.push(
            MenuItem::new(
                format!("Материал: {name}"),
                &format!("m_assign/{name}"),
                false,
            )
            .group("Меш")
            .icon("material"),
        );
    }
    items
}

fn panel(context: &Value, lock: bool) -> Ui {
    if let Some(object) = context.get("object").filter(|value| value.is_object()) {
        if let Some(multi) = context.get("multi").filter(|value| value.is_object()) {
            return Ui::column(multi_panel(object, multi, lock));
        }
        return Ui::column(object_panel(object, lock));
    }
    if let Some(file) = context.get("file").filter(|value| value.is_object()) {
        return Ui::column(file_panel(file));
    }
    Ui::label("Ничего не выбрано")
}

fn kind_name(kind: &str) -> &'static str {
    match kind {
        "folder" => "Папка",
        "scene" => "Сцена",
        "script" => "Скрипт",
        "avatar" => "Аватар",
        "shader" => "Шейдер",
        "image" => "Изображение",
        "model" => "Модель",
        "audio" => "Аудио",
        "material" => "Материал",
        "prefab" => "Префаб",
        "data" => "Данные",
        "text" => "Текст",
        _ => "Файл",
    }
}

/// A selected resource: name, kind, size, uses by the scene and a preview.
fn file_panel(file: &Value) -> Vec<Ui> {
    let path = file["path"].as_str().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or(path);
    let kind = file["kind"].as_str().unwrap_or("file");
    let mut info = kind_name(kind).to_string();
    if file["dir"] != true {
        info = format!("{info} · {} байт", file["size"].as_u64().unwrap_or(0));
    }
    let mut children = vec![
        Ui::heading(name.to_string()),
        Ui::hint(format!("Assets/{path}")),
        Ui::label(info),
    ];
    let uses: Vec<&str> = file["uses"]
        .as_array()
        .map(|uses| uses.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !uses.is_empty() {
        children.push(Ui::label(format!("Используется: {}", uses.join(", "))));
    }
    // The asset inspector (asset_section role) draws the file's details.
    children.push(Ui::slot("inspector.components"));
    if kind == "image" {
        children.push(Ui::separator());
        children.push(Ui::image(path, 220.0));
    }
    if let Some(text) = file["text"].as_str() {
        children.push(Ui::separator());
        let rows = text.lines().count().clamp(3, 24) as u32;
        children.push(Ui::text_area("", text, rows, kind != "text", "preview").read_only());
    }
    children
}

/// Apply to each object where possible: objects that cannot take the
/// change (a camera, one that already has the component) are skipped; it
/// fails only when no object accepted it.
fn each(ids: &[u64], mut apply: impl FnMut(u64) -> PluginResult<Value>) -> PluginResult<()> {
    let mut last_error = None;
    let mut applied = false;
    for &id in ids {
        match apply(id) {
            Ok(_) => applied = true,
            Err(error) => last_error = Some(error),
        }
    }
    match (applied, last_error) {
        (false, Some(error)) => Err(error),
        _ => Ok(()),
    }
}

/// An edit of several selected objects; the host undoes it as one step.
fn multi_event(parts: &[&str], value: &Value, lock: bool) -> PluginResult<()> {
    let context = host::call("project_session.inspect", json!({}))?;
    let objects = context["multi"]["objects"]
        .as_array()
        .cloned()
        .ok_or_else(|| PluginError::invalid("several objects are not selected"))?;
    let ids: Vec<u64> = objects
        .iter()
        .filter_map(|object| object["id"].as_u64())
        .collect();
    let count = context["multi"]["count"].as_u64().unwrap_or(0);
    if count > ids.len() as u64 {
        return many_event(parts, value, lock);
    }
    let set_all = |edit: &dyn Fn(&mut Value)| -> PluginResult<()> {
        let transforms: Vec<Value> = objects
            .iter()
            .map(|object| {
                let mut transform = object["transform"].clone();
                edit(&mut transform);
                json!({"id": object["id"], "transform": transform})
            })
            .collect();
        host::call(
            "project_session.set_transforms",
            json!({ "transforms": transforms }),
        )
        .map(|_| ())
    };
    match parts {
        [field @ ("m_translation" | "m_rotation")] => {
            let axis = value["axis"]
                .as_u64()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?
                as usize;
            let number = value["value"]
                .as_f64()
                .filter(|number| number.is_finite())
                .ok_or_else(|| PluginError::invalid("expected a number"))?;
            let (field, number) = if *field == "m_rotation" {
                ("rotation", number.to_radians())
            } else {
                ("translation", number)
            };
            set_all(&|transform| transform[field][axis] = json!(number))
        }
        // Each object keeps its own proportions when locked.
        ["m_scale"] => {
            let (axis, number) = axis_value(value)?;
            set_all(&|transform| {
                transform["scale"] = json!(scaled(scale_of(transform), axis, number, lock))
            })
        }
        ["m_reset"] => set_all(
            &|transform| *transform = json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0]}),
        ),
        ["m_add", kind] => {
            if !matches!(
                *kind,
                "audio" | "particles" | "animator" | "rigidbody" | "box" | "sphere"
            ) {
                return Err(PluginError::invalid(format!("unknown component {kind}")));
            }
            each(&ids, |id| match *kind {
                "audio" => host::call("project_session.add_audio", json!({ "id": id })),
                "particles" => host::call("project_session.add_particles", json!({ "id": id })),
                "animator" => host::call("project_session.add_animator", json!({ "id": id })),
                "rigidbody" => host::call("project_session.add_rigidbody", json!({ "id": id })),
                shape => host::call(
                    "project_session.add_collider",
                    json!({"id": id, "shape": shape}),
                ),
            })
        }
        ["m_assign", name @ ..] if !name.is_empty() => each(&ids, |id| {
            host::call(
                "project_session.assign_material",
                json!({"id": id, "name": name.join("/")}),
            )
        }),
        _ => Err(PluginError::invalid(format!(
            "unknown action {}",
            parts.join("/")
        ))),
    }
}

/// An edit of more objects than the editor lists: it changes them itself.
fn many_event(parts: &[&str], value: &Value, lock: bool) -> PluginResult<()> {
    let input = match parts {
        ["m_reset"] => json!({"reset": true}),
        [field @ ("m_translation" | "m_rotation" | "m_scale")] => {
            let (axis, number) = axis_value(value)?;
            let number = if *field == "m_rotation" {
                number.to_radians()
            } else {
                number
            };
            json!({"field": field.trim_start_matches("m_"), "axis": axis, "value": number, "keep_proportions": lock})
        }
        _ => {
            return Err(PluginError::invalid(
                "Компонент и материал добавляются не больше чем 500 объектам за раз",
            ))
        }
    };
    host::call("project_session.edit_selected", input).map(|_| ())
}

fn parse_id(text: &str) -> PluginResult<u64> {
    text.parse()
        .map_err(|_| PluginError::invalid(format!("not an object id: {text}")))
}

fn event(event: UiEvent, lock: bool) -> PluginResult<()> {
    if event.panel != PANEL {
        return Err(PluginError::invalid(format!("no panel {}", event.panel)));
    }
    let parts: Vec<&str> = event.action.split('/').collect();
    let value = &event.value;
    let float = || {
        value
            .as_f64()
            .ok_or_else(|| PluginError::invalid("expected a number"))
    };
    let object = |id: u64| host::call("project_session.object", json!({ "id": id }));
    if parts[0].starts_with("m_") {
        return multi_event(&parts, value, lock);
    }
    match parts.as_slice() {
        ["rename", id] => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected a name"))?;
            host::call(
                "project_session.rename",
                json!({"id": parse_id(id)?, "name": name}),
            )?;
        }
        ["active", id] => {
            let active = value
                .as_bool()
                .ok_or_else(|| PluginError::invalid("expected true or false"))?;
            host::call(
                "project_session.set_active",
                json!({"id": parse_id(id)?, "active": active}),
            )?;
        }
        ["tag", id] => {
            let tag = value
                .as_str()
                .ok_or_else(|| PluginError::invalid("expected a tag"))?;
            host::call(
                "project_session.set_tag",
                json!({"id": parse_id(id)?, "tag": tag}),
            )?;
        }
        [field @ ("translation" | "rotation"), id] => {
            let id = parse_id(id)?;
            let axis = value["axis"]
                .as_u64()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?
                as usize;
            let number = value["value"]
                .as_f64()
                .ok_or_else(|| PluginError::invalid("expected a number"))?;
            let mut transform = object(id)?["transform"].clone();
            transform[*field][axis] = json!(if *field == "rotation" {
                number.to_radians()
            } else {
                number
            });
            host::call(
                "project_session.set_transform",
                json!({"id": id, "transform": transform}),
            )?;
        }
        ["reset", id] => {
            host::call(
                "project_session.set_transform",
                json!({"id": parse_id(id)?, "transform": {
                    "translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0]}}),
            )?;
        }
        ["assign", id, name @ ..] if !name.is_empty() => {
            host::call(
                "project_session.assign_material",
                json!({"id": parse_id(id)?, "name": name.join("/")}),
            )?;
        }
        ["new_script", id] => {
            let id = parse_id(id)?;
            let name = new_script_name(value, &object(id)?)?;
            host::call(
                "project_session.create_script",
                json!({"id": id, "name": name}),
            )?;
        }
        ["script_sort", sort] => {
            host::call("project_session.set_script_sort", json!({ "sort": sort }))?;
        }
        ["script_favorite", path @ ..] if !path.is_empty() => {
            host::call(
                "project_session.set_script_favorite",
                json!({"path": path.join("/"), "favorite": value.as_bool().unwrap_or(true)}),
            )?;
        }
        ["attach", id, path @ ..] if !path.is_empty() => {
            host::call(
                "project_session.attach_script",
                json!({"id": parse_id(id)?, "path": path.join("/")}),
            )?;
        }
        ["add", id, kind] => {
            let id = parse_id(id)?;
            match *kind {
                "audio" => {
                    host::call("project_session.add_audio", json!({ "id": id }))?;
                }
                "particles" => {
                    host::call("project_session.add_particles", json!({ "id": id }))?;
                }
                "animator" => {
                    host::call("project_session.add_animator", json!({ "id": id }))?;
                }
                "rigidbody" => {
                    host::call("project_session.add_rigidbody", json!({ "id": id }))?;
                }
                shape @ ("box" | "sphere") => {
                    host::call(
                        "project_session.add_collider",
                        json!({"id": id, "shape": shape}),
                    )?;
                }
                "script" => {
                    let name = base_name(object(id)?["name"].as_str().unwrap_or_default());
                    with_free_name(&name, |name| {
                        host::call(
                            "project_session.create_script",
                            json!({"id": id, "name": name}),
                        )
                    })?;
                }
                "material" => {
                    let name = format!(
                        "{} Material",
                        object(id)?["name"].as_str().unwrap_or("Object")
                    );
                    // A material file in Materials/, assigned to the object.
                    with_free_name(&base_name(&name), |name| {
                        host::call(
                            "project_session.create_material",
                            json!({"folder": "Materials", "name": name, "id": id}),
                        )
                    })?;
                }
                other => return Err(PluginError::invalid(format!("unknown component {other}"))),
            }
        }
        [field @ ("translation" | "rotation"), id, axis] => {
            let id = parse_id(id)?;
            let axis: usize = axis
                .parse()
                .ok()
                .filter(|axis| *axis < 3)
                .ok_or_else(|| PluginError::invalid("axis must be 0, 1 or 2"))?;
            let mut transform = object(id)?["transform"].clone();
            let number = if *field == "rotation" {
                float()?.to_radians()
            } else {
                float()?
            };
            transform[*field][axis] = json!(number);
            host::call(
                "project_session.set_transform",
                json!({"id": id, "transform": transform}),
            )?;
        }
        // `{axis, value}` from the vector; a plain number sets all axes.
        ["scale", id] => {
            let id = parse_id(id)?;
            let mut transform = object(id)?["transform"].clone();
            let scale = match value.as_f64() {
                Some(number) => [clamp_scale(number); 3],
                None => {
                    let (axis, number) = axis_value(value)?;
                    scaled(scale_of(&transform), axis, number, lock)
                }
            };
            transform["scale"] = json!(scale);
            host::call(
                "project_session.set_transform",
                json!({"id": id, "transform": transform}),
            )?;
        }
        [field @ ("fov" | "main"), id] => {
            let id = parse_id(id)?;
            let camera = object(id)?["camera"].clone();
            if camera.is_null() {
                return Err(PluginError::invalid("the object has no camera"));
            }
            let mut settings = camera["settings"].clone();
            let mut main = camera["main"].as_bool().unwrap_or(false);
            if *field == "fov" {
                settings["fov_degrees"] = json!(float()?);
            } else {
                main = value
                    .as_bool()
                    .ok_or_else(|| PluginError::invalid("expected true or false"))?;
            }
            host::call(
                "project_session.edit_camera",
                json!({"id": id, "settings": settings, "main": main}),
            )?;
        }
        ["delete", id] => {
            host::call(
                "project_session.request_delete",
                json!({"id": parse_id(id)?}),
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

impl Plugin for Inspector {
    fn describe() -> Description {
        Description::new().panel(PANEL, "Инспектор (WASM)")
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "ui_panel" => {
                let requested = input.get("panel").and_then(Value::as_str).unwrap_or(PANEL);
                if requested != PANEL {
                    return Err(PluginError::invalid(format!("no panel {requested}")));
                }
                let context = input.get("context").cloned().unwrap_or(Value::Null);
                serde_json::to_value(panel(&context, self.lock_scale))
                    .map_err(|error| PluginError::invalid(error.to_string()))
            }
            "ui_event" => {
                let event: UiEvent = parse(input)?;
                if event.panel == PANEL && event.action == "lock_scale" {
                    self.lock_scale = event
                        .value
                        .as_bool()
                        .ok_or_else(|| PluginError::invalid("expected true or false"))?;
                    return Ok(Value::Null);
                }
                self::event(event, self.lock_scale)?;
                Ok(Value::Null)
            }
            _ => Err(PluginError::unknown_command(name)),
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_json(&self.lock_scale)
    }

    fn load_state(&mut self, state: &[u8]) -> PluginResult<()> {
        if let Some(lock) = load_json(state)? {
            self.lock_scale = lock;
        }
        Ok(())
    }
}

axiom_plugin!(Inspector);

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_plugin_sdk::host::mock;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn multi_context() -> Value {
        let transform = |x: f64, scale: f64| json!({"translation": [x, 1.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": scale});
        json!({
            "object": {"id": 3, "name": "B", "transform": transform(2.0, 1.0), "materials": ["Steel"]},
            "multi": {"count": 2, "objects": [
                {"id": 2, "name": "A", "transform": transform(1.0, 1.0)},
                {"id": 3, "name": "B", "transform": transform(2.0, 1.0)}
            ]},
            "file": null
        })
    }

    #[test]
    fn locked_scale_keeps_proportions() {
        assert_eq!(scaled([1.0, 2.0, 4.0], 1, 4.0, false), [1.0, 4.0, 4.0]);
        assert_eq!(scaled([1.0, 2.0, 4.0], 1, 4.0, true), [2.0, 4.0, 8.0]);
        assert_eq!(scaled([1.0, 1.0, 1.0], 0, 0.0, false)[0], 0.001);
        // Negative scale mirrors; the lock carries the sign to all axes.
        assert_eq!(scaled([1.0, 2.0, 1.0], 0, -1.0, false), [-1.0, 2.0, 1.0]);
        assert_eq!(scaled([1.0, 2.0, 1.0], 0, -2.0, true), [-2.0, -4.0, -2.0]);
        assert_eq!(scale_of(&json!({"scale": 2.0})), [2.0; 3]);
        assert_eq!(
            scale_of(&json!({"scale": [1.0, 2.0, 3.0]})),
            [1.0, 2.0, 3.0]
        );
    }

    #[test]
    fn edits_several_objects_at_once() {
        let panel = serde_json::to_value(panel(&multi_context(), false)).unwrap();
        let text = panel.to_string();
        assert!(text.contains("2 объекта"), "{text}");
        assert!(text.contains(r#""mixed":[true,false,false]"#), "{text}");
        assert!(!text.contains(r#""mixed":true"#), "scale is shared: {text}");
        assert!(text.contains("m_add/audio") && text.contains("m_assign/Steel"));
        // Colliders and Rigidbody come from their own plugins.
        assert!(!text.contains("m_add/rigidbody"));
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input.clone()));
            match name {
                "project_session.inspect" => Ok(multi_context()),
                "project_session.add_audio" if input["id"] == 2 => {
                    Err(PluginError::invalid("already has one"))
                }
                _ => Ok(Value::Null),
            }
        });
        let mut plugin = Inspector::default();
        let send = |plugin: &mut Inspector, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        send(
            &mut plugin,
            "m_translation",
            json!({"axis": 1, "value": 5.0}),
        )
        .unwrap();
        send(&mut plugin, "m_rotation", json!({"axis": 0, "value": 90.0})).unwrap();
        send(&mut plugin, "m_add/audio", Value::Null).unwrap();
        assert!(send(&mut plugin, "m_add/engine", Value::Null).is_err());
        let calls = calls.borrow();
        let writes: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name == "project_session.set_transforms")
            .collect();
        let moved = &writes[0].1["transforms"];
        assert_eq!(moved[0]["transform"]["translation"], json!([1.0, 5.0, 0.0]));
        assert_eq!(moved[1]["transform"]["translation"], json!([2.0, 5.0, 0.0]));
        let turned = writes[1].1["transforms"][1]["transform"]["rotation"][0]
            .as_f64()
            .unwrap();
        assert!((turned - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        let audio = calls
            .iter()
            .filter(|(name, _)| name == "project_session.add_audio")
            .count();
        assert_eq!(audio, 2, "tried on both; one already had a source");
        mock::clear();
    }

    #[test]
    fn very_many_objects_are_edited_by_the_editor() {
        let mut context = multi_context();
        context["multi"]["count"] = json!(7000);
        context["multi"]["mixed"] = json!({"translation": [false, true, false],
            "rotation": [false, false, false], "scale": [false, false, false]});
        let text = serde_json::to_string(&panel(&context, false)).unwrap();
        assert!(text.contains("7000 объектов"), "{text}");
        assert!(text.contains(r#""mixed":[false,true,false]"#), "{text}");
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.inspect" {
                context.clone()
            } else {
                Value::Null
            })
        });
        let value = json!({"axis": 2, "value": 4.0});
        multi_event(&["m_scale"], &value, true).unwrap();
        multi_event(&["m_reset"], &Value::Null, true).unwrap();
        assert!(multi_event(&["m_assign", "Brick"], &Value::Null, false).is_err());
        let calls = calls.borrow();
        assert_eq!(calls.len(), 5);
        assert_eq!(calls[1].0, "project_session.edit_selected");
        let scale = json!({"field": "scale", "axis": 2, "value": 4.0, "keep_proportions": true});
        assert_eq!(calls[1].1, scale);
        assert_eq!(calls[3].1, json!({"reset": true}));
        mock::clear();
    }

    fn object() -> Value {
        json!({
            "id": 2, "name": "Player", "parent": null,
            "transform": {"translation": [1.0, 2.0, 3.0], "rotation": [0.0, 0.0, 0.0], "scale": 1.0},
            "camera": {"settings": {"fov_degrees": 60.0}, "main": false},
            "collider": {"node": 2, "half_extents": [0.5, 0.5, 0.5], "dynamic": true},
            "script": "scripts/player.rhai", "material": null, "materials": []
        })
    }

    #[test]
    fn edits_transform_and_camera_from_the_current_object() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.object" {
                object()
            } else {
                Value::Null
            })
        });
        let send =
            |action: &str, value: Value| json!({"panel": PANEL, "action": action, "value": value});
        let send_event = send;
        let mut plugin = Inspector::default();
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"object": object(), "file": null}}),
            )
            .unwrap();
        let text = tree.to_string();
        assert!(text.contains(r#""action":"translation/2""#), "{text}");
        assert!(text.contains("inspector.components"));
        assert!(!text.contains("fov/2"), "camera is a separate section");
        // Add Component lists what is missing: no collider (present), no
        // script (present); no material on a camera.
        assert!(!text.contains("add/2/box") && !text.contains("add/2/script"));
        let bare = json!({"id": 5, "name": "Crate", "asset": "box.json",
            "transform": {"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": 1.0},
            "camera": null, "collider": null, "collider_add_blocked": null,
            "rigidbody_add_blocked": null, "script": null,
            "script_files": [{"path": "Scripts/b.rhai", "users": 2}, {"path": "Scripts/AI/a.rhai", "users": 0}],
            "material": null, "materials": ["Steel"]});
        let items = serde_json::to_string(&add_items(&bare)).unwrap();
        assert!(!items.contains("add/5/box") && !items.contains("add/5/rigidbody"));
        for action in [
            "new_script/5",
            "attach/5/Scripts/AI/a.rhai",
            "add/5/audio",
            "add/5/material",
            "assign/5/Steel",
        ] {
            assert!(items.contains(action), "{action}: {items}");
        }
        plugin
            .invoke(
                "ui_event",
                send_event("translation/2", json!({"axis": 2, "value": 7.0})),
            )
            .unwrap();

        plugin
            .invoke("ui_event", send("translation/2/1", json!(5.0)))
            .unwrap();
        plugin
            .invoke("ui_event", send("rotation/2/0", json!(90.0)))
            .unwrap();
        plugin
            .invoke("ui_event", send("main/2", json!(true)))
            .unwrap();
        plugin
            .invoke("ui_event", send("reset/2", Value::Null))
            .unwrap();
        // Scale per axis; with the lock the other axes follow.
        plugin
            .invoke(
                "ui_event",
                send("scale/2", json!({"axis": 0, "value": 2.0})),
            )
            .unwrap();
        plugin
            .invoke("ui_event", send("lock_scale", json!(true)))
            .unwrap();
        let state = plugin.save_state();
        let mut restored = Inspector::default();
        restored.load_state(&state).unwrap();
        assert!(restored.lock_scale);
        plugin
            .invoke(
                "ui_event",
                send("scale/2", json!({"axis": 1, "value": 3.0})),
            )
            .unwrap();
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"object": object(), "file": null}}),
            )
            .unwrap();
        assert!(
            tree.to_string()
                .contains(r#""action":"lock_scale","type":"checkbox","value":true"#)
                || tree.to_string().contains(r#""value":true"#)
        );
        let calls = calls.borrow();
        let edits: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect();
        assert_eq!(
            edits[0].1["transform"]["translation"],
            json!([1.0, 2.0, 7.0])
        );
        assert_eq!(
            edits[1].1["transform"]["translation"],
            json!([1.0, 5.0, 3.0])
        );
        let rotation = edits[2].1["transform"]["rotation"][0].as_f64().unwrap();
        assert!((rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        assert_eq!(edits[3].0, "project_session.edit_camera");
        assert_eq!(edits[3].1["main"], true);
        assert_eq!(edits[3].1["settings"]["fov_degrees"], 60.0);
        assert_eq!(edits[4].1["transform"]["scale"], json!([1.0, 1.0, 1.0]));
        assert_eq!(edits[5].1["transform"]["scale"], json!([2.0, 1.0, 1.0]));
        assert_eq!(edits[6].1["transform"]["scale"], json!([3.0, 3.0, 3.0]));
        assert_eq!(
            edits[4].1["transform"]["translation"],
            json!([0.0, 0.0, 0.0])
        );
        mock::clear();
    }

    #[test]
    fn renders_files_and_empty_selection() {
        let mut plugin = Inspector::default();
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": {"object": null, "file": {"path": "a.txt", "size": 3}}}))
            .unwrap();
        assert_eq!(tree["children"][0]["text"], "a.txt");
        let tree = plugin
            .invoke(
                "ui_panel",
                json!({"panel": PANEL, "context": {"object": null, "file": {
                "path": "Art/sky.png", "size": 9, "dir": false, "kind": "image", "text": null,
                "uses": ["материал «Sky»"]}}}),
            )
            .unwrap();
        assert_eq!(tree["children"][0]["text"], "sky.png");
        assert_eq!(tree["children"][4]["name"], "inspector.components");
        assert_eq!(tree["children"][6]["type"], "image");
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": {"object": null, "file": {
                "path": "Scripts/a.rhai", "size": 9, "dir": false, "kind": "script", "text": "fn start(ctx) { ctx }",
                "uses": []}}}))
            .unwrap();
        assert_eq!(tree["children"][5]["read_only"], true);
        let tree = plugin
            .invoke("ui_panel", json!({"panel": PANEL, "context": null}))
            .unwrap();
        assert_eq!(tree["type"], "label");
        assert!(plugin
            .invoke(
                "ui_event",
                json!({"panel": PANEL, "action": "translation/2/7", "value": 1})
            )
            .is_err());
    }

    #[test]
    fn new_scripts_are_named_and_existing_ones_listed_by_folder() {
        let object = json!({"id": 5, "name": "Player One", "script": null,
            "script_add_blocked": null,
            "script_files": [{"path": "Scripts/Move.rhai", "users": 3}, {"path": "Scripts/AI/Patrol.rhai", "users": 0}]});
        let items = script_items(&object);
        let new: Vec<_> = items.iter().filter(|item| item.prompt.is_some()).collect();
        assert_eq!(new.len(), 2, "at the end of the categories and on Скрипты");
        assert_eq!(new[0].prompt.as_deref(), Some("Player_One"));
        let patrol = items.iter().find(|item| item.label == "Patrol").unwrap();
        assert_eq!(
            (patrol.section.as_str(), patrol.group.as_str()),
            ("Scripts/AI", "Скрипты")
        );
        assert_eq!(patrol.action, "attach/5/Scripts/AI/Patrol.rhai");
        let moved = items.iter().find(|item| item.label == "Move").unwrap();
        assert_eq!(moved.note, "×3");
        // The page says why nothing can be added.
        let mut taken = object.clone();
        taken["script"] = json!("Scripts/Move.rhai");
        assert_eq!(script_items(&taken).len(), 5, "more scripts can be added");
        taken["script_add_blocked"] = json!("The object holds the most scripts it can.");
        let items = script_items(&taken);
        assert_eq!(items.len(), 1);
        assert!(items[0].disabled && items[0].label == "На объекте уже 32 скрипта");

        let calls = Rc::new(RefCell::new(Vec::new()));
        let log = calls.clone();
        let context = object.clone();
        mock::install(move |name, input| {
            log.borrow_mut().push((name.to_owned(), input));
            Ok(if name == "project_session.object" {
                context.clone()
            } else {
                Value::Null
            })
        });
        let mut plugin = Inspector::default();
        let send = |plugin: &mut Inspector, action: &str, value: Value| {
            plugin.invoke(
                "ui_event",
                json!({"panel": PANEL, "action": action, "value": value}),
            )
        };
        send(&mut plugin, "new_script/5", json!(" Jump ")).unwrap();
        send(&mut plugin, "attach/5/Scripts/AI/Patrol.rhai", Value::Null).unwrap();
        send(&mut plugin, "script_sort/usage", Value::Null).unwrap();
        send(
            &mut plugin,
            "script_favorite/Scripts/AI/Patrol.rhai",
            json!(true),
        )
        .unwrap();
        assert!(
            send(&mut plugin, "new_script/5", json!("move")).is_err(),
            "exists"
        );
        assert!(send(&mut plugin, "new_script/5", json!("a/b")).is_err());
        assert!(send(&mut plugin, "new_script/5", json!("")).is_err());
        mock::clear();
        let calls = calls.borrow();
        let writes: Vec<_> = calls
            .iter()
            .filter(|(name, _)| name != "project_session.object")
            .collect();
        assert_eq!(writes.len(), 4);
        assert_eq!(writes[0].0, "project_session.create_script");
        assert_eq!(writes[0].1, json!({"id": 5, "name": "Jump"}));
        assert_eq!(writes[1].0, "project_session.attach_script");
        assert_eq!(writes[1].1["path"], "Scripts/AI/Patrol.rhai");
        assert_eq!(writes[2].0, "project_session.set_script_sort");
        assert_eq!(writes[2].1, json!({"sort": "usage"}));
        assert_eq!(writes[3].0, "project_session.set_script_favorite");
        assert_eq!(
            writes[3].1,
            json!({"path": "Scripts/AI/Patrol.rhai", "favorite": true})
        );
    }

    #[test]
    fn starred_and_recent_scripts_come_first_and_usage_sorts_the_rest() {
        let mut object = json!({"id": 5, "name": "P", "script_sort": "folder", "script_files": [
            {"path": "Scripts/A.rhai", "users": 0, "favorite": false, "recent": 1},
            {"path": "Scripts/B.rhai", "users": 4, "favorite": true, "recent": 0},
            {"path": "Scripts/C.rhai", "users": 4, "favorite": false, "recent": 0},
            {"path": "D.rhai", "users": 1, "favorite": false, "recent": null}]});
        // As the menu lists them: order, then section, then name.
        let page = |object: &Value| {
            let mut items = script_items(object);
            items.retain(|item| item.group == "Скрипты" && item.prompt.is_none());
            items.sort_by_key(|item| (item.order, item.section.clone(), item.label.clone()));
            items
                .iter()
                .map(|item| format!("{}/{}", item.section, item.label))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            page(&object),
            [
                "/Сортировка",
                "Избранное/B",
                "Недавние/C",
                "Недавние/A",
                "Assets/D",
                "Scripts/A",
                "Scripts/B",
                "Scripts/C"
            ]
        );
        let star = script_items(&object)
            .into_iter()
            .find(|item| item.label == "B")
            .and_then(|item| item.star);
        assert_eq!(star, Some((true, "script_favorite/Scripts/B.rhai".into())));
        object["script_sort"] = json!("usage");
        assert_eq!(
            page(&object)[4..],
            [
                "По использованию/B",
                "По использованию/C",
                "По использованию/D",
                "По использованию/A"
            ]
        );
    }
}
