//! What a script declares about itself, like a MonoBehaviour's public
//! fields and `[DefaultExecutionOrder]`:
//!
//! ```rhai
//! fn fields() {
//!     #{
//!         speed: 5.0,                 // number
//!         lives: 3,                   // integer
//!         jump: true,                 // toggle
//!         label: "Игрок",             // text
//!         offset: vec3(0.0, 1.0, 0.0),
//!         tint: color(1.0, 0.5, 0.0),
//!         target: object(),           // an object of the scene
//!         hit: asset("sound"),        // a project file
//!         mode: choice("walk", ["walk", "run"]),
//!         power: slider(0.5, 0.0, 1.0),
//!         stats: data("EnemyStats"),  // a data asset of that script
//!     }
//! }
//! fn order() { -100 }                 // runs before order 0
//! ```
//!
//! Every object holding the script sets its own values in the Inspector;
//! scripts read them as `ctx.fields.speed`.
use axiom_core::{Error, Result};
use rhai::{Array, Dynamic, Engine, ImmutableString, Map, FLOAT, INT};
use serde::Serialize;
use serde_json::{json, Value};

/// Most public fields of one script.
pub const MAX_FIELDS: usize = 64;
/// Execution orders lie in −10000…10000 (lower first, like Unity).
pub const MAX_ORDER: i64 = 10_000;
const MARK: &str = "__field";

/// How a field is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Number,
    Integer,
    Toggle,
    Text,
    Vector,
    Color,
    Object,
    Asset,
    Choice,
    Slider,
    /// A data asset (`.adata`, Unity's ScriptableObject) of a data script:
    /// scripts read its field values as a map.
    Data,
}

/// A public field: its name, how it is edited and its default value
/// (JSON: numbers, booleans, text, `[x, y, z]`, `[r, g, b, a]`, an object
/// id or null, an asset path).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldSpec {
    pub name: String,
    pub kind: FieldKind,
    pub default: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// For assets: the kind of file (sound, image, prefab, material,
    /// script, data, any); for data fields: the data script's name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

/// What a script declares and which functions it has.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScriptInfo {
    /// In declaration order.
    pub fields: Vec<FieldSpec>,
    /// Execution order (`fn order()`; 0 without it).
    pub order: i32,
    /// Lifecycle functions present (awake, start, update…).
    pub functions: Vec<String>,
    /// Functions taking (ctx, value): event handlers and UI calls.
    pub handlers: Vec<String>,
    /// Libraries named in `fn uses()`.
    pub uses: Vec<String>,
}

fn marked(kind: &str) -> Map {
    let mut map = Map::new();
    map.insert(MARK.into(), Dynamic::from(ImmutableString::from(kind)));
    map
}

/// An f32 as the f64 a person would write (0.1, not 0.100000001…).
fn wide(value: FLOAT) -> f64 {
    value.to_string().parse().unwrap_or(value as f64)
}

fn float(value: &Dynamic) -> Option<FLOAT> {
    value
        .as_float()
        .ok()
        .or_else(|| value.as_int().ok().map(|v| v as FLOAT))
        .filter(|v| v.is_finite())
}

fn floats(items: &[FLOAT]) -> Array {
    items.iter().map(|v| Dynamic::from(*v)).collect()
}

/// The field declaration helpers (`vec3`, `color`, `object`, `asset`,
/// `choice`, `slider`), harmless outside `fn fields()`.
pub(crate) fn register(engine: &mut Engine) {
    engine.register_fn("vec3", |x: FLOAT, y: FLOAT, z: FLOAT| {
        let mut map = marked("vector");
        map.insert("value".into(), Dynamic::from(floats(&[x, y, z])));
        map
    });
    let color = |r: FLOAT, g: FLOAT, b: FLOAT, a: FLOAT| {
        let mut map = marked("color");
        map.insert("value".into(), Dynamic::from(floats(&[r, g, b, a])));
        map
    };
    engine.register_fn("color", move |r: FLOAT, g: FLOAT, b: FLOAT| {
        color(r, g, b, 1.0)
    });
    engine.register_fn("color", color);
    engine.register_fn("object", || marked("object"));
    engine.register_fn("data", |script: ImmutableString| {
        let mut map = marked("data");
        map.insert("script".into(), Dynamic::from(script));
        map
    });
    engine.register_fn("asset", |kind: ImmutableString| {
        let mut map = marked("asset");
        map.insert("kind".into(), Dynamic::from(kind));
        map
    });
    engine.register_fn("choice", |value: ImmutableString, options: Array| {
        let mut map = marked("choice");
        map.insert("value".into(), Dynamic::from(value));
        map.insert("options".into(), Dynamic::from(options));
        map
    });
    let slider = |value: FLOAT, min: FLOAT, max: FLOAT| {
        let mut map = marked("slider");
        map.insert("value".into(), Dynamic::from(value));
        map.insert("min".into(), Dynamic::from(min));
        map.insert("max".into(), Dynamic::from(max));
        map
    };
    engine.register_fn("slider", slider);
    engine.register_fn("slider", move |value: INT, min: INT, max: INT| {
        slider(value as FLOAT, min as FLOAT, max as FLOAT)
    });
}

const ASSET_KINDS: [&str; 8] = [
    "sound", "image", "prefab", "material", "script", "data", "model", "any",
];

/// A field from its declared default.
fn spec(name: &str, value: &Dynamic) -> Result<FieldSpec> {
    let bad = |what: &str| Error(format!("field {name}: {what}"));
    let mut spec = FieldSpec {
        name: name.to_owned(),
        kind: FieldKind::Number,
        default: Value::Null,
        min: None,
        max: None,
        options: Vec::new(),
        asset: None,
    };
    if value.is_float() {
        spec.default = json!(wide(
            float(value).ok_or_else(|| bad("not a finite number"))?
        ));
    } else if let Ok(number) = value.as_int() {
        spec.kind = FieldKind::Integer;
        spec.default = json!(number);
    } else if let Ok(flag) = value.as_bool() {
        spec.kind = FieldKind::Toggle;
        spec.default = json!(flag);
    } else if value.is_string() {
        spec.kind = FieldKind::Text;
        let text = value.clone().into_string().unwrap_or_default();
        if text.chars().count() > 1024 {
            return Err(bad("text longer than 1024 characters"));
        }
        spec.default = json!(text);
    } else if let Some(map) = value.clone().try_cast::<Map>() {
        let kind = map
            .get(MARK)
            .and_then(|kind| kind.clone().into_string().ok())
            .ok_or_else(|| {
                bad("use a number, true/false, text, vec3(), color(), object(), asset(), choice() or slider()")
            })?;
        let numbers = |count: usize| -> Result<Value> {
            let items = map
                .get("value")
                .and_then(|value| value.clone().try_cast::<Array>())
                .filter(|items| items.len() == count)
                .ok_or_else(|| bad("expected numbers"))?;
            let numbers: Option<Vec<f64>> =
                items.iter().map(|item| float(item).map(wide)).collect();
            Ok(json!(numbers.ok_or_else(|| bad("expected numbers"))?))
        };
        match kind.as_str() {
            "vector" => {
                spec.kind = FieldKind::Vector;
                spec.default = numbers(3)?;
            }
            "color" => {
                spec.kind = FieldKind::Color;
                spec.default = numbers(4)?;
            }
            "object" => spec.kind = FieldKind::Object,
            "data" => {
                spec.kind = FieldKind::Data;
                let script = map
                    .get("script")
                    .and_then(|script| script.clone().into_string().ok())
                    .filter(|script| !script.is_empty() && script.len() <= 64)
                    .ok_or_else(|| bad("data(\"ScriptName\") names the data script"))?;
                spec.asset = Some(script);
                spec.default = json!("");
            }
            "asset" => {
                spec.kind = FieldKind::Asset;
                let asset = map
                    .get("kind")
                    .and_then(|kind| kind.clone().into_string().ok())
                    .filter(|kind| ASSET_KINDS.contains(&kind.as_str()))
                    .ok_or_else(|| {
                        bad(&format!("asset kind is one of {}", ASSET_KINDS.join(", ")))
                    })?;
                spec.asset = Some(asset);
                spec.default = json!("");
            }
            "choice" => {
                spec.kind = FieldKind::Choice;
                let options: Vec<String> = map
                    .get("options")
                    .and_then(|options| options.clone().try_cast::<Array>())
                    .map(|options| {
                        options
                            .into_iter()
                            .filter_map(|option| option.into_string().ok())
                            .collect()
                    })
                    .unwrap_or_default();
                let value = map
                    .get("value")
                    .and_then(|value| value.clone().into_string().ok())
                    .unwrap_or_default();
                if options.is_empty() || options.len() > 64 || !options.contains(&value) {
                    return Err(bad(
                        "choice(value, [options]) needs value among 1…64 options",
                    ));
                }
                spec.options = options;
                spec.default = json!(value);
            }
            "slider" => {
                spec.kind = FieldKind::Slider;
                let get = |key: &str| map.get(key).and_then(float);
                let (Some(value), Some(min), Some(max)) = (get("value"), get("min"), get("max"))
                else {
                    return Err(bad("slider(value, min, max) needs numbers"));
                };
                if min >= max {
                    return Err(bad("slider needs min < max"));
                }
                spec.min = Some(wide(min));
                spec.max = Some(wide(max));
                spec.default = json!(wide(value.clamp(min, max)));
            }
            _ => return Err(bad("unknown field type")),
        }
    } else {
        return Err(bad(
            "use a number, true/false, text, vec3(), color(), object(), asset(), choice() or slider()",
        ));
    }
    Ok(spec)
}

/// Where `name` is declared in the source of `fn fields()`, to keep the
/// declaration order (Rhai maps are sorted by name).
fn declared_at(source: &str, name: &str) -> usize {
    let start = source.find("fn fields").unwrap_or(0);
    let body = &source[start..];
    let mut from = 0;
    while let Some(found) = body[from..].find(name) {
        let at = from + found;
        let before = body[..at].chars().next_back();
        let after = body[at + name.len()..].trim_start();
        let word_start = before.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if word_start && after.starts_with(':') {
            return start + at;
        }
        from = at + name.len();
    }
    usize::MAX
}

/// Read `fn fields()` and `fn order()` of a compiled script.
pub(crate) fn read_info(
    engine: &Engine,
    ast: &rhai::AST,
    source: &str,
) -> Result<(Vec<FieldSpec>, i32)> {
    let has = |name: &str| {
        ast.iter_functions()
            .any(|function| function.name == name && function.params.is_empty())
    };
    let mut fields = Vec::new();
    if has("fields") {
        let value: Dynamic = engine
            .call_fn(&mut rhai::Scope::new(), ast, "fields", ())
            .map_err(|error| Error(format!("fn fields(): {error}")))?;
        let map = value
            .try_cast::<Map>()
            .ok_or_else(|| Error("fn fields() must return a map #{ name: default }".into()))?;
        if map.len() > MAX_FIELDS {
            return Err(Error(format!("a script has at most {MAX_FIELDS} fields")));
        }
        for (name, value) in &map {
            if name.len() > 64 || name.starts_with('_') {
                return Err(Error(format!(
                    "field name {name} is too long or starts with _"
                )));
            }
            fields.push(spec(name, value)?);
        }
        fields.sort_by_key(|field| declared_at(source, &field.name));
    }
    let mut order = 0;
    if has("order") {
        let value: Dynamic = engine
            .call_fn(&mut rhai::Scope::new(), ast, "order", ())
            .map_err(|error| Error(format!("fn order(): {error}")))?;
        let number = value
            .as_int()
            .ok()
            .filter(|order| (-MAX_ORDER..=MAX_ORDER).contains(order))
            .ok_or_else(|| {
                Error(format!(
                    "fn order() must return an integer −{MAX_ORDER}…{MAX_ORDER}"
                ))
            })?;
        order = number as i32;
    }
    Ok((fields, order))
}

/// A field's value for a script: the object's value when it fits the
/// field, else the default.
pub fn runtime_value(spec: &FieldSpec, value: Option<&Value>) -> Dynamic {
    runtime_value_with(spec, value, &Default::default())
}

/// [`runtime_value`] with the data assets the object's fields name
/// (path → field values): a data field reads as that map, () without one.
pub fn runtime_value_with(
    spec: &FieldSpec,
    value: Option<&Value>,
    data: &std::collections::BTreeMap<String, Value>,
) -> Dynamic {
    let value = value
        .and_then(|value| check_value(spec, value).ok())
        .unwrap_or_else(|| spec.default.clone());
    if spec.kind == FieldKind::Data {
        return value
            .as_str()
            .and_then(|path| data.get(path))
            .map_or(Dynamic::UNIT, json_to_dynamic);
    }
    to_dynamic(spec, &value)
}

/// A JSON value as a script value (objects become maps).
pub fn json_to_dynamic(value: &Value) -> Dynamic {
    match value {
        Value::Null => Dynamic::UNIT,
        Value::Bool(flag) => Dynamic::from(*flag),
        Value::Number(number) => match number.as_i64() {
            Some(integer) if number.is_i64() => Dynamic::from(integer as INT),
            _ => Dynamic::from(number.as_f64().unwrap_or_default() as FLOAT),
        },
        Value::String(text) => Dynamic::from(ImmutableString::from(text.as_str())),
        Value::Array(items) => Dynamic::from(items.iter().map(json_to_dynamic).collect::<Array>()),
        Value::Object(map) => Dynamic::from(
            map.iter()
                .map(|(key, item)| (key.as_str().into(), json_to_dynamic(item)))
                .collect::<Map>(),
        ),
    }
}

fn to_dynamic(spec: &FieldSpec, value: &Value) -> Dynamic {
    match spec.kind {
        FieldKind::Number | FieldKind::Slider => {
            Dynamic::from(value.as_f64().unwrap_or_default() as FLOAT)
        }
        FieldKind::Integer => Dynamic::from(value.as_i64().unwrap_or_default() as INT),
        FieldKind::Toggle => Dynamic::from(value.as_bool().unwrap_or_default()),
        FieldKind::Text | FieldKind::Asset | FieldKind::Choice | FieldKind::Data => {
            Dynamic::from(ImmutableString::from(value.as_str().unwrap_or_default()))
        }
        FieldKind::Vector | FieldKind::Color => Dynamic::from(
            value
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| Dynamic::from(item.as_f64().unwrap_or_default() as FLOAT))
                .collect::<Array>(),
        ),
        // An object id, −1 for none.
        FieldKind::Object => Dynamic::from(value.as_u64().map_or(-1, |id| id as INT)),
    }
}

/// Check (and normalise) a value set for a field: the right type, finite
/// numbers in range, a listed option. Returns the value to store.
pub fn check_value(spec: &FieldSpec, value: &Value) -> Result<Value> {
    let bad = || Error(format!("field {}: wrong value {value}", spec.name));
    let number = |value: &Value| {
        value
            .as_f64()
            .filter(|v| v.is_finite() && v.abs() <= 1e9)
            .ok_or_else(bad)
    };
    Ok(match spec.kind {
        FieldKind::Number => json!(number(value)?),
        FieldKind::Slider => {
            json!(number(value)?.clamp(spec.min.unwrap_or(f64::MIN), spec.max.unwrap_or(f64::MAX)))
        }
        FieldKind::Integer => json!(value
            .as_i64()
            .or_else(|| value
                .as_f64()
                .filter(|v| v.fract() == 0.0)
                .map(|v| v as i64))
            .filter(|v| v.abs() <= 1_000_000_000)
            .ok_or_else(bad)?),
        FieldKind::Toggle => json!(value.as_bool().ok_or_else(bad)?),
        FieldKind::Text => {
            let text = value.as_str().ok_or_else(bad)?;
            if text.chars().count() > 1024 {
                return Err(bad());
            }
            json!(text)
        }
        FieldKind::Asset => {
            let path = value.as_str().ok_or_else(bad)?;
            if path.len() > 256
                || path.contains(['\\', ':', '\0'])
                || path.split('/').any(|part| part == "..")
            {
                return Err(bad());
            }
            json!(path)
        }
        FieldKind::Data => {
            let path = value.as_str().ok_or_else(bad)?;
            if !path.is_empty()
                && (!path.ends_with(".adata")
                    || path.len() > 256
                    || path.contains(['\\', ':', '\0'])
                    || path.split('/').any(|part| part == ".."))
            {
                return Err(bad());
            }
            json!(path)
        }
        FieldKind::Choice => {
            let option = value.as_str().ok_or_else(bad)?;
            if !spec.options.iter().any(|known| known == option) {
                return Err(bad());
            }
            json!(option)
        }
        FieldKind::Vector | FieldKind::Color => {
            let count = if spec.kind == FieldKind::Vector { 3 } else { 4 };
            let items = value
                .as_array()
                .filter(|items| items.len() == count)
                .ok_or_else(bad)?;
            let numbers: Result<Vec<f64>> = items.iter().map(number).collect();
            json!(numbers?)
        }
        FieldKind::Object => match value {
            Value::Null => Value::Null,
            value => json!(value
                .as_u64()
                .filter(|id| *id <= u32::MAX as u64)
                .ok_or_else(bad)?),
        },
    })
}

/// A script's field values as `ctx.fields`.
pub(crate) fn field_map(
    specs: &[FieldSpec],
    values: &serde_json::Map<String, Value>,
    data: &std::collections::BTreeMap<String, Value>,
) -> Map {
    specs
        .iter()
        .map(|spec| {
            (
                spec.name.as_str().into(),
                runtime_value_with(spec, values.get(&spec.name), data),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(source: &str) -> Result<(Vec<FieldSpec>, i32)> {
        let mut engine = Engine::new();
        register(&mut engine);
        let ast = engine
            .compile(source)
            .map_err(|error| Error(error.to_string()))?;
        read_info(&engine, &ast, source)
    }

    #[test]
    fn fields_keep_declaration_order_types_and_defaults() {
        let (fields, order) = info(
            r#"
            fn fields() {
                #{
                    speed: 5.0,
                    lives: 3,
                    jump: true,
                    label: "Игрок",
                    offset: vec3(0.0, 1.0, 0.0),
                    tint: color(1.0, 0.5, 0.0),
                    target: object(),
                    hit: asset("sound"),
                    mode: choice("walk", ["walk", "run"]),
                    power: slider(2.0, 0.0, 1.0),
                }
            }
            fn order() { -100 }
            fn update(ctx) { ctx }
            "#,
        )
        .unwrap();
        assert_eq!(order, -100);
        let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "speed", "lives", "jump", "label", "offset", "tint", "target", "hit", "mode",
                "power"
            ]
        );
        let kinds: Vec<_> = fields.iter().map(|field| field.kind).collect();
        use FieldKind::*;
        assert_eq!(
            kinds,
            [Number, Integer, Toggle, Text, Vector, Color, Object, Asset, Choice, Slider]
        );
        assert_eq!(fields[5].default, json!([1.0, 0.5, 0.0, 1.0]));
        assert_eq!(fields[7].asset.as_deref(), Some("sound"));
        assert_eq!(fields[9].default, json!(1.0), "clamped");
        // Values: the object's when valid, else the default.
        assert_eq!(
            runtime_value(&fields[0], Some(&json!(9.5)))
                .as_float()
                .unwrap(),
            9.5
        );
        assert_eq!(
            runtime_value(&fields[0], Some(&json!("x")))
                .as_float()
                .unwrap(),
            5.0
        );
        assert_eq!(runtime_value(&fields[6], None).as_int().unwrap(), -1);
        assert_eq!(
            runtime_value(&fields[6], Some(&json!(7))).as_int().unwrap(),
            7
        );
        assert!(check_value(&fields[8], &json!("fly")).is_err());
        assert_eq!(check_value(&fields[9], &json!(3.0)).unwrap(), json!(1.0));
        assert!(check_value(&fields[1], &json!(1.5)).is_err());
        assert!(check_value(&fields[7], &json!("../x.ogg")).is_err());
        // A data field reads its asset's values as a map.
        let (data_fields, _) = info("fn fields() { #{ stats: data(\"Stats\") } }").unwrap();
        assert_eq!(data_fields[0].kind, FieldKind::Data);
        assert_eq!(data_fields[0].asset.as_deref(), Some("Stats"));
        let assets = std::collections::BTreeMap::from([(
            "Data/Goblin.adata".to_owned(),
            json!({"hp": 30, "speed": 2.5}),
        )]);
        let value = runtime_value_with(&data_fields[0], Some(&json!("Data/Goblin.adata")), &assets);
        let map = value.try_cast::<Map>().unwrap();
        assert_eq!(map["hp"].as_int().unwrap(), 30);
        assert_eq!(map["speed"].as_float().unwrap(), 2.5);
        assert!(runtime_value_with(&data_fields[0], None, &assets).is_unit());
        assert!(check_value(&data_fields[0], &json!("Data/x.json")).is_err());
    }

    #[test]
    fn bad_declarations_are_refused() {
        for source in [
            "fn fields() { 5 }",
            "fn fields() { #{ a: [1, 2] } }",
            "fn fields() { #{ a: choice(\"x\", [\"y\"]) } }",
            "fn fields() { #{ a: slider(1.0, 2.0, 1.0) } }",
            "fn fields() { #{ a: asset(\"rocket\") } }",
            "fn order() { 99999 }",
            "fn order() { 1.5 }",
        ] {
            assert!(info(source).is_err(), "{source}");
        }
        assert_eq!(info("fn update(ctx) { ctx }").unwrap(), (Vec::new(), 0));
    }
}
