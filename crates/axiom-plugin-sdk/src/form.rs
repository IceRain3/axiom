//! Settings forms for Inspector sections: describe a component's fields
//! once, then draw them as property rows ([`rows`]) and apply an edited
//! value back to the settings JSON ([`apply`]) with the field's limits.
//! Actions are `"<key>/<id>"`; [`split_action`] reads them back.
use crate::ui::Ui;
use crate::{json, PluginError, PluginResult, Value};

/// How a field is edited and stored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    /// A number with a slider.
    Slider {
        min: f64,
        max: f64,
    },
    /// A number typed or dragged; `integer` rounds it.
    Number {
        step: f64,
        min: f64,
        max: f64,
        integer: bool,
    },
    Toggle,
    /// `[r, g, b]` or, with `alpha`, `[r, g, b, a]` in 0..1.
    Color {
        alpha: bool,
    },
    /// Two numbers (start and end, min and max).
    Pair {
        step: f64,
        min: f64,
        max: f64,
    },
    /// Three numbers.
    Vector {
        step: f64,
        min: f64,
        max: f64,
    },
    /// One of `(stored value, label)`.
    Choice(&'static [(&'static str, &'static str)]),
    /// `[bool, bool]` as two checkboxes with these texts (actions
    /// `"<key>.0/<id>"` and `"<key>.1/<id>"`).
    Flags2([&'static str; 2]),
    /// A number or `null`: a checkbox switches it on (action
    /// `"<key>.on/<id>"`), then the number edits it.
    Optional {
        step: f64,
        min: f64,
        max: f64,
    },
    /// Four numbers with these axis letters (padding: left, right, top,
    /// bottom).
    Vector4 {
        axes: [&'static str; 4],
        step: f64,
        min: f64,
        max: f64,
    },
}

/// One field of a settings object.
#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
    /// Shown only when this returns true for the settings.
    pub when: Option<fn(&Value) -> bool>,
}

impl Field {
    pub const fn new(key: &'static str, label: &'static str, kind: FieldKind) -> Self {
        Self {
            key,
            label,
            kind,
            when: None,
        }
    }

    /// Show the field only when `when` holds.
    pub const fn when(mut self, when: fn(&Value) -> bool) -> Self {
        self.when = Some(when);
        self
    }
}

/// A slider field.
pub const fn slider(key: &'static str, label: &'static str, min: f64, max: f64) -> Field {
    Field::new(key, label, FieldKind::Slider { min, max })
}

/// A number field.
pub const fn number(
    key: &'static str,
    label: &'static str,
    step: f64,
    min: f64,
    max: f64,
) -> Field {
    Field::new(
        key,
        label,
        FieldKind::Number {
            step,
            min,
            max,
            integer: false,
        },
    )
}

/// A whole-number field.
pub const fn integer(key: &'static str, label: &'static str, min: f64, max: f64) -> Field {
    Field::new(
        key,
        label,
        FieldKind::Number {
            step: 1.0,
            min,
            max,
            integer: true,
        },
    )
}

pub const fn toggle(key: &'static str, label: &'static str) -> Field {
    Field::new(key, label, FieldKind::Toggle)
}

pub const fn color(key: &'static str, label: &'static str, alpha: bool) -> Field {
    Field::new(key, label, FieldKind::Color { alpha })
}

pub const fn pair(key: &'static str, label: &'static str, step: f64, min: f64, max: f64) -> Field {
    Field::new(key, label, FieldKind::Pair { step, min, max })
}

pub const fn vector(
    key: &'static str,
    label: &'static str,
    step: f64,
    min: f64,
    max: f64,
) -> Field {
    Field::new(key, label, FieldKind::Vector { step, min, max })
}

pub const fn flags2(key: &'static str, label: &'static str, texts: [&'static str; 2]) -> Field {
    Field::new(key, label, FieldKind::Flags2(texts))
}

pub const fn optional(
    key: &'static str,
    label: &'static str,
    step: f64,
    min: f64,
    max: f64,
) -> Field {
    Field::new(key, label, FieldKind::Optional { step, min, max })
}

pub const fn vector4(
    key: &'static str,
    label: &'static str,
    axes: [&'static str; 4],
    step: f64,
    min: f64,
    max: f64,
) -> Field {
    Field::new(
        key,
        label,
        FieldKind::Vector4 {
            axes,
            step,
            min,
            max,
        },
    )
}

pub const fn choice(
    key: &'static str,
    label: &'static str,
    options: &'static [(&'static str, &'static str)],
) -> Field {
    Field::new(key, label, FieldKind::Choice(options))
}

fn numbers(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|item| item.as_f64().unwrap_or(0.0))
        .collect()
}

/// Property rows for the visible `fields` of `settings`, with actions
/// `"<key>/<id>"`.
pub fn rows(settings: &Value, fields: &[Field], id: u64) -> Vec<Ui> {
    fields
        .iter()
        .filter(|field| field.when.is_none_or(|when| when(settings)))
        .map(|field| {
            let action = format!("{}/{id}", field.key);
            let value = &settings[field.key];
            let widget = match field.kind {
                // A row, so each checkbox shows its text.
                FieldKind::Flags2(texts) => Ui::row([0, 1].map(|index| {
                    Ui::checkbox(
                        texts[index],
                        value[index].as_bool().unwrap_or(false),
                        &format!("{}.{index}/{id}", field.key),
                    )
                })),
                FieldKind::Optional { step, .. } => {
                    let current = value.as_f64();
                    return Ui::property(
                        field.label,
                        [
                            Ui::checkbox("", current.is_some(), &format!("{}.on/{id}", field.key)),
                            Ui::number("", current.unwrap_or(0.0), step, &action)
                                .disabled(current.is_none()),
                        ],
                    );
                }
                FieldKind::Vector4 { axes, step, .. } => {
                    let mut values = numbers(value);
                    values.resize(4, 0.0);
                    Ui::vector(values, step, &action).axis_labels(axes)
                }
                FieldKind::Slider { min, max } => {
                    Ui::slider("", value.as_f64().unwrap_or(min), min, max, &action)
                }
                FieldKind::Number { step, min, .. } => {
                    Ui::number("", value.as_f64().unwrap_or(min), step, &action)
                }
                FieldKind::Toggle => Ui::checkbox("", value.as_bool().unwrap_or(false), &action),
                FieldKind::Color { .. } => {
                    let mut rgba = [1.0_f32; 4];
                    for (channel, value) in rgba.iter_mut().zip(numbers(value)) {
                        *channel = value as f32;
                    }
                    Ui::color("", rgba, &action)
                }
                FieldKind::Pair { step, .. } => {
                    let mut pair = numbers(value);
                    pair.resize(2, 0.0);
                    Ui::vector(pair, step, &action)
                }
                FieldKind::Vector { step, .. } => {
                    let mut vector = numbers(value);
                    vector.resize(3, 0.0);
                    Ui::vector(vector, step, &action)
                }
                FieldKind::Choice(options) => {
                    let current = value.as_str().unwrap_or_default();
                    let label = options
                        .iter()
                        .find(|(stored, _)| *stored == current)
                        .or(options.first())
                        .map_or("", |(_, label)| *label);
                    Ui::select(
                        "",
                        label,
                        options
                            .iter()
                            .map(|(_, label)| (*label).to_owned())
                            .collect::<Vec<_>>(),
                        &action,
                    )
                }
            };
            Ui::property(field.label, [widget])
        })
        .collect()
}

/// Set the field `key` of `settings` from an edited `value`, clamped to
/// the field's limits. Unknown keys and values of the wrong type fail.
pub fn apply(settings: &mut Value, fields: &[Field], key: &str, value: &Value) -> PluginResult<()> {
    // Parts of a field: "<key>.0", "<key>.1" (Flags2), "<key>.on" (Optional).
    let (key, part) = match key.split_once('.') {
        Some((key, part)) => (key, Some(part)),
        None => (key, None),
    };
    let field = fields
        .iter()
        .find(|field| field.key == key)
        .ok_or_else(|| PluginError::invalid(format!("unknown field {key}")))?;
    match (field.kind, part) {
        (FieldKind::Flags2(_), Some(index @ ("0" | "1"))) => {
            let on = value
                .as_bool()
                .ok_or_else(|| PluginError::invalid(format!("{key} expects a boolean")))?;
            let mut flags = [
                settings[key][0].as_bool().unwrap_or(false),
                settings[key][1].as_bool().unwrap_or(false),
            ];
            flags[usize::from(index == "1")] = on;
            if !settings.is_object() {
                *settings = json!({});
            }
            settings[key] = json!(flags);
            return Ok(());
        }
        (FieldKind::Optional { min, max, .. }, Some("on")) => {
            let on = value
                .as_bool()
                .ok_or_else(|| PluginError::invalid(format!("{key} expects a boolean")))?;
            if !settings.is_object() {
                *settings = json!({});
            }
            settings[key] = if on {
                json!(0.0_f64.clamp(min, max))
            } else {
                Value::Null
            };
            return Ok(());
        }
        (_, Some(part)) => {
            return Err(PluginError::invalid(format!("unknown field {key}.{part}")));
        }
        _ => {}
    }
    let number = || {
        value
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid(format!("{key} expects a number")))
    };
    // The host's vector widget sends one axis: `{"axis": i, "value": x}`.
    let merged;
    let value = if let Some(axis) = value.get("axis") {
        let axis = axis
            .as_u64()
            .filter(|axis| *axis < 4)
            .ok_or_else(|| PluginError::invalid(format!("{key}: bad axis")))?
            as usize;
        let number = value["value"]
            .as_f64()
            .filter(|value| value.is_finite())
            .ok_or_else(|| PluginError::invalid(format!("{key} expects a number")))?;
        let count = match field.kind {
            FieldKind::Pair { .. } => 2,
            FieldKind::Vector { .. } => 3,
            FieldKind::Vector4 { .. } => 4,
            _ => return Err(PluginError::invalid(format!("{key} has no axes"))),
        };
        if axis >= count {
            return Err(PluginError::invalid(format!("{key}: bad axis")));
        }
        let mut current = numbers(&settings[key]);
        current.resize(count, 0.0);
        current[axis] = number;
        merged = json!(current);
        &merged
    } else {
        value
    };
    let list = |count: usize| -> PluginResult<Vec<f64>> {
        let items = value
            .as_array()
            .ok_or_else(|| PluginError::invalid(format!("{key} expects {count} numbers")))?;
        let parsed: Vec<f64> = items
            .iter()
            .filter_map(Value::as_f64)
            .filter(|value| value.is_finite())
            .collect();
        if parsed.len() < count || items.len() != parsed.len() {
            return Err(PluginError::invalid(format!(
                "{key} expects {count} numbers"
            )));
        }
        Ok(parsed)
    };
    if !settings.is_object() {
        *settings = json!({});
    }
    settings[key] = match field.kind {
        FieldKind::Slider { min, max } => json!(number()?.clamp(min, max)),
        FieldKind::Number {
            min, max, integer, ..
        } => {
            let value = number()?.clamp(min, max);
            if integer {
                json!(value.round() as i64)
            } else {
                json!(value)
            }
        }
        FieldKind::Toggle => json!(value
            .as_bool()
            .ok_or_else(|| PluginError::invalid(format!("{key} expects a boolean")))?),
        FieldKind::Color { alpha } => {
            let mut rgba = list(3)?;
            rgba.resize(4, 1.0);
            rgba.truncate(if alpha { 4 } else { 3 });
            json!(rgba
                .iter()
                .map(|channel| channel.clamp(0.0, 1.0))
                .collect::<Vec<_>>())
        }
        FieldKind::Pair { min, max, .. } => {
            let pair = list(2)?;
            json!([pair[0].clamp(min, max), pair[1].clamp(min, max)])
        }
        FieldKind::Vector { min, max, .. } => {
            let vector = list(3)?;
            json!(vector[..3]
                .iter()
                .map(|value| value.clamp(min, max))
                .collect::<Vec<_>>())
        }
        FieldKind::Vector4 { min, max, .. } => {
            let vector = list(4)?;
            json!(vector[..4]
                .iter()
                .map(|value| value.clamp(min, max))
                .collect::<Vec<_>>())
        }
        FieldKind::Optional { min, max, .. } => json!(number()?.clamp(min, max)),
        FieldKind::Flags2(_) => {
            return Err(PluginError::invalid(format!(
                "{key} is edited by its parts"
            )));
        }
        FieldKind::Choice(options) => {
            let name = value
                .as_str()
                .ok_or_else(|| PluginError::invalid(format!("{key} expects a choice")))?;
            let (stored, _) = options
                .iter()
                .find(|(stored, label)| *label == name || *stored == name)
                .ok_or_else(|| PluginError::invalid(format!("unknown {key} {name}")))?;
            json!(stored)
        }
    };
    Ok(())
}

/// `"<key>/<id>"` → `(key, id)`.
pub fn split_action(action: &str) -> PluginResult<(&str, u64)> {
    let (key, id) = action
        .split_once('/')
        .ok_or_else(|| PluginError::invalid("unknown action"))?;
    let id = id
        .parse()
        .map_err(|_| PluginError::invalid("bad object id"))?;
    Ok((key, id))
}

/// The object and, when it is part of a multi-selection, every selected
/// object (a section context's `selection`): edits apply to all of them.
pub fn targets(context: &Value, id: u64) -> Vec<u64> {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: &[(&str, &str)] = &[("disc", "Круг"), ("square", "Квадрат")];
    const FIELDS: &[Field] = &[
        slider("size", "Размер", 0.0, 10.0),
        integer("count", "Число", 1.0, 100.0),
        toggle("on", "Вкл."),
        color("tint", "Цвет", false),
        color("fill", "Заливка", true),
        pair("width", "Ширина", 0.1, 0.0, 5.0),
        vector("gravity", "Гравитация", 0.1, -10.0, 10.0),
        choice("shape", "Форма", SHAPES),
    ];

    #[test]
    fn rows_follow_the_fields_and_edits_are_clamped() {
        let mut settings = json!({"size": 1.0, "count": 3, "on": true, "tint": [1, 0, 0],
            "fill": [0, 1, 0, 0.5], "width": [1, 0], "gravity": [0, -9.8, 0], "shape": "disc"});
        let text = serde_json::to_string(&rows(&settings, FIELDS, 7)).unwrap();
        for part in ["size/7", "count/7", "shape/7", "Круг", "Гравитация"] {
            assert!(text.contains(part), "{part}");
        }
        apply(&mut settings, FIELDS, "size", &json!(42)).unwrap();
        assert_eq!(settings["size"], 10.0);
        apply(&mut settings, FIELDS, "count", &json!(2.6)).unwrap();
        assert_eq!(settings["count"], 3);
        apply(&mut settings, FIELDS, "tint", &json!([2, 0.5, -1, 0.3])).unwrap();
        assert_eq!(settings["tint"], json!([1.0, 0.5, 0.0]));
        apply(&mut settings, FIELDS, "fill", &json!([0.2, 0.2, 0.2])).unwrap();
        assert_eq!(settings["fill"], json!([0.2, 0.2, 0.2, 1.0]));
        apply(&mut settings, FIELDS, "gravity", &json!([0, -99, 0])).unwrap();
        assert_eq!(settings["gravity"][1], -10.0);
        apply(&mut settings, FIELDS, "shape", &json!("Квадрат")).unwrap();
        assert_eq!(settings["shape"], "square");
        for (key, bad) in [
            ("size", json!("big")),
            ("on", json!(1)),
            ("width", json!([1])),
            ("gravity", json!([0, "x", 0])),
            ("shape", json!("hex")),
            ("nope", json!(1)),
        ] {
            assert!(apply(&mut settings, FIELDS, key, &bad).is_err(), "{key}");
        }
        // Two flags, an optional number and four numbers.
        let more: &[Field] = &[
            flags2("expand", "Растянуть", ["Ширина", "Высота"]),
            optional("min_width", "Мин. ширина", 1.0, 0.0, 1000.0),
            vector4(
                "padding",
                "Отступы",
                ["Л", "П", "В", "Н"],
                1.0,
                -10.0,
                100.0,
            ),
        ];
        let mut layout =
            json!({"expand": [false, true], "min_width": null, "padding": [0, 0, 0, 0]});
        let text = serde_json::to_string(&rows(&layout, more, 3)).unwrap();
        assert!(text.contains("expand.0/3") && text.contains("min_width.on/3"));
        assert!(text.contains(r#""labels":["Л","П","В","Н"]"#), "{text}");
        apply(&mut layout, more, "expand.0", &json!(true)).unwrap();
        assert_eq!(layout["expand"], json!([true, true]));
        apply(&mut layout, more, "min_width.on", &json!(true)).unwrap();
        apply(&mut layout, more, "min_width", &json!(5000)).unwrap();
        assert_eq!(layout["min_width"], 1000.0);
        apply(&mut layout, more, "min_width.on", &json!(false)).unwrap();
        assert!(layout["min_width"].is_null());
        apply(&mut layout, more, "padding", &json!([5, 500, -50, 1])).unwrap();
        assert_eq!(layout["padding"], json!([5.0, 100.0, -10.0, 1.0]));
        assert!(apply(&mut layout, more, "expand", &json!(true)).is_err());
        // One axis from the host's vector widget.
        apply(
            &mut layout,
            more,
            "padding",
            &json!({"axis": 2, "value": 7.0}),
        )
        .unwrap();
        assert_eq!(layout["padding"], json!([5.0, 100.0, 7.0, 1.0]));
        apply(
            &mut layout,
            more,
            "padding",
            &json!({"axis": 1, "value": 900.0}),
        )
        .unwrap();
        assert_eq!(layout["padding"][1], 100.0, "clamped");
        assert!(apply(
            &mut layout,
            more,
            "padding",
            &json!({"axis": 4, "value": 1.0})
        )
        .is_err());
        assert!(apply(
            &mut layout,
            more,
            "min_width",
            &json!({"axis": 0, "value": 1.0})
        )
        .is_err());
        assert!(apply(&mut layout, more, "expand.7", &json!(true)).is_err());
        // Conditional fields.
        let only: &[Field] = &[
            toggle("on", "On"),
            slider("rate", "Rate", 0.0, 1.0).when(|settings| settings["on"] == true),
        ];
        assert_eq!(rows(&json!({"on": false}), only, 1).len(), 1);
        assert_eq!(rows(&json!({"on": true}), only, 1).len(), 2);
        assert_eq!(split_action("size/12").unwrap(), ("size", 12));
        assert!(split_action("size").is_err());
        assert_eq!(targets(&json!({"selection": [1, 2]}), 2), [1, 2]);
        assert_eq!(targets(&json!({"selection": [1, 2]}), 5), [5]);
    }
}
