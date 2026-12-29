//! Vectors, rotations, colours, interpolation and noise for scripts
//! (Unity's Vector3, Quaternion, Color and Mathf).
use glam::{EulerRot, Quat, Vec3};
use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString, FLOAT, INT};

pub(crate) type Outcome<T> = std::result::Result<T, Box<EvalAltResult>>;

/// A colour: red, green, blue and alpha, 0…1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4], pub Tone);

/// What the numbers of a colour mean. Light in the world is counted in
/// amounts of light, pictures and the interface in what a screen is told:
/// "#808080" looks half as bright as white, yet sends a fifth of its light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    /// `color(r, g, b)`: taken by whoever uses it as its own.
    #[default]
    Plain,
    /// Of an element of the interface.
    Screen,
    /// Written as "#rrggbb": looks the same everywhere.
    Code,
}

impl Color {
    pub fn plain(parts: [f32; 4]) -> Self {
        Self(parts, Tone::Plain)
    }

    /// For the world: amounts of light.
    pub fn world(self) -> [f32; 4] {
        let [r, g, b, a] = self.0;
        match self.1 {
            Tone::Code => [to_light(r), to_light(g), to_light(b), a],
            _ => self.0,
        }
    }

    /// The same colour as if it was written "#rrggbb".
    fn coded(self) -> Self {
        let [r, g, b, a] = self.0;
        match self.1 {
            Tone::Plain => Self([to_code(r), to_code(g), to_code(b), a], Tone::Code),
            _ => Self(self.0, Tone::Code),
        }
    }

    /// Between two; one that is written as a code makes both so.
    fn mix(self, other: Self, t: f32) -> Self {
        let (a, b) = match (self.1, other.1) {
            (Tone::Code, _) | (_, Tone::Code) => (self.coded(), other.coded()),
            _ => (self, other),
        };
        let tone = if a.1 == b.1 { a.1 } else { Tone::Plain };
        let parts = std::array::from_fn(|i| a.0[i] + (b.0[i] - a.0[i]) * t);
        Self(parts, tone)
    }
}

/// sRGB, as screens and pictures have it, to light and back.
fn to_light(part: f32) -> f32 {
    if part <= 0.04045 {
        part / 12.92
    } else {
        ((part + 0.055) / 1.055).powf(2.4)
    }
}

fn to_code(part: f32) -> f32 {
    if part <= 0.003_130_8 {
        part * 12.92
    } else {
        part.powf(1.0 / 2.4) * 1.055 - 0.055
    }
}

pub(crate) fn fail<T>(text: impl Into<String>) -> Outcome<T> {
    Err(text.into().into())
}

pub(crate) fn number(value: &Dynamic) -> Option<f32> {
    value
        .as_float()
        .ok()
        .or_else(|| value.as_int().ok().map(|v| v as FLOAT))
        .filter(|v| v.is_finite())
}

/// A vector: `vec3(x, y, z)` or `[x, y, z]`.
pub(crate) fn vector(value: &Dynamic) -> Option<Vec3> {
    if let Some(vector) = value.clone().try_cast::<Vec3>() {
        return vector.is_finite().then_some(vector);
    }
    let items = value.clone().try_cast::<Array>()?;
    let mut out = [0.0_f32; 3];
    if items.len() != 3 {
        return None;
    }
    for (slot, item) in out.iter_mut().zip(&items) {
        *slot = number(item)?;
    }
    Some(Vec3::from_array(out))
}

/// A colour of the world: `color(r, g, b)`, `[r, g, b]`, `[r, g, b, a]` or
/// `"#rrggbb"`, which is what a screen shows and becomes light here.
pub(crate) fn color(value: &Dynamic) -> Option<[f32; 4]> {
    any_color(value).map(Color::world)
}

/// The same for the interface, which is drawn as a screen has it.
pub(crate) fn screen_color(value: &Dynamic) -> Option<[f32; 4]> {
    any_color(value).map(|color| color.0)
}

fn any_color(value: &Dynamic) -> Option<Color> {
    if let Some(color) = value.clone().try_cast::<Color>() {
        return Some(color);
    }
    if let Ok(text) = value.clone().into_string() {
        let hex = text.strip_prefix('#')?;
        if hex.len() != 6 || !hex.is_ascii() {
            return None;
        }
        let part = |at: usize| {
            u8::from_str_radix(&hex[at..at + 2], 16)
                .ok()
                .map(|v| f32::from(v) / 255.0)
        };
        return Some(Color([part(0)?, part(2)?, part(4)?, 1.0], Tone::Code));
    }
    if let Some(vector) = value.clone().try_cast::<Vec3>() {
        return Some(Color::plain([vector.x, vector.y, vector.z, 1.0]));
    }
    let items = value.clone().try_cast::<Array>()?;
    let mut out = [1.0_f32; 4];
    if !(3..=4).contains(&items.len()) {
        return None;
    }
    for (slot, item) in out.iter_mut().zip(&items) {
        *slot = number(item)?;
    }
    Some(Color::plain(out))
}

/// A rotation: a quaternion or angles in degrees.
pub(crate) fn rotation(value: &Dynamic) -> Option<Quat> {
    if let Some(quat) = value.clone().try_cast::<Quat>() {
        return Some(quat);
    }
    vector(value).map(from_degrees)
}

/// Angles in degrees, in the order the Inspector uses.
pub(crate) fn from_degrees(angles: Vec3) -> Quat {
    Quat::from_euler(
        EulerRot::XYZ,
        angles.x.to_radians(),
        angles.y.to_radians(),
        angles.z.to_radians(),
    )
}

pub(crate) fn to_degrees(quat: Quat) -> Vec3 {
    let (x, y, z) = quat.to_euler(EulerRot::XYZ);
    Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
}

/// The rotation whose forward (+Z) is `direction`.
pub(crate) fn look_rotation(direction: Vec3, up: Vec3) -> Quat {
    let forward = direction.normalize_or_zero();
    if forward == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    let mut right = up.cross(forward);
    if right.length_squared() < 1e-8 {
        right = if forward.y.abs() > 0.9 {
            Vec3::X
        } else {
            Vec3::Y.cross(forward)
        };
    }
    let right = right.normalize();
    Quat::from_mat3(&glam::Mat3::from_cols(right, forward.cross(right), forward)).normalize()
}

/// The shortest turn from one angle to another, degrees −180…180.
fn delta_angle(from: f32, to: f32) -> f32 {
    let delta = (to - from).rem_euclid(360.0);
    if delta > 180.0 {
        delta - 360.0
    } else {
        delta
    }
}

fn step(from: f32, to: f32, by: f32) -> f32 {
    if (to - from).abs() <= by {
        to
    } else {
        from + (to - from).signum() * by
    }
}

/// Unity's SmoothDamp: the next value and velocity.
fn smooth_damp(from: f32, to: f32, velocity: f32, time: f32, dt: f32) -> (f32, f32) {
    let time = time.max(1e-4);
    let omega = 2.0 / time;
    let x = omega * dt;
    let decay = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = from - to;
    let temp = (velocity + omega * change) * dt;
    let mut next_velocity = (velocity - omega * temp) * decay;
    let mut next = to + (change + temp) * decay;
    if (to - from > 0.0) == (next > to) {
        next = to;
        next_velocity = 0.0;
    }
    (next, next_velocity)
}

/// Smooth noise 0…1 (Unity's Mathf.PerlinNoise).
pub(crate) fn noise(x: f32, y: f32) -> f32 {
    let gradient = |ix: i32, iy: i32, dx: f32, dy: f32| {
        let mut hash =
            (ix as u32).wrapping_mul(0x9E37_79B1) ^ (iy as u32).wrapping_mul(0x85EB_CA77);
        hash = (hash ^ (hash >> 15)).wrapping_mul(0x2C1B_3C6D);
        hash = (hash ^ (hash >> 12)).wrapping_mul(0x297A_2D39);
        let angle = (hash >> 8) as f32 / 16_777_216.0 * std::f32::consts::TAU;
        angle.cos() * dx + angle.sin() * dy
    };
    let (ix, iy) = (x.floor(), y.floor());
    let (fx, fy) = (x - ix, y - iy);
    let (ix, iy) = (ix as i32, iy as i32);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(fx), fade(fy));
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let next = (ix.wrapping_add(1), iy.wrapping_add(1));
    let value = lerp(
        lerp(
            gradient(ix, iy, fx, fy),
            gradient(next.0, iy, fx - 1.0, fy),
            u,
        ),
        lerp(
            gradient(ix, next.1, fx, fy - 1.0),
            gradient(next.0, next.1, fx - 1.0, fy - 1.0),
            u,
        ),
        v,
    );
    (value * 0.707 + 0.5).clamp(0.0, 1.0)
}

/// A small repeatable random generator (xorshift*).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Random(u64);

impl Default for Random {
    fn default() -> Self {
        Self::new(1)
    }
}

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 0…1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / 16_777_216.0
    }

    pub fn range(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.unit()
    }

    /// An integer from `from` up to and including `to`.
    pub fn integer(&mut self, from: INT, to: INT) -> INT {
        let (from, to) = (from.min(to), from.max(to));
        let span = (to as i128 - from as i128 + 1) as u128;
        (from as i128 + (u128::from(self.next()) % span) as i128) as INT
    }

    /// A point on the sphere of radius 1.
    pub fn direction(&mut self) -> Vec3 {
        let z = self.range(-1.0, 1.0);
        let angle = self.range(0.0, std::f32::consts::TAU);
        let r = (1.0 - z * z).max(0.0).sqrt();
        Vec3::new(r * angle.cos(), r * angle.sin(), z)
    }
}

/// A value as errors tell of it: a number as it is, else its kind.
pub(crate) fn told(value: &Dynamic) -> String {
    if let Ok(number) = value.as_float() {
        return if number.is_nan() {
            "NaN (a division by zero, or a root of a negative number)".into()
        } else {
            number.to_string()
        };
    }
    if let Ok(number) = value.as_int() {
        return number.to_string();
    }
    match value.clone().try_cast::<Vec3>() {
        Some(vector) if !vector.is_finite() => {
            format!("a vec3 with a number that is none: {vector}")
        }
        _ => value.type_name().to_owned(),
    }
}

fn numbers<const N: usize>(name: &str, values: [&Dynamic; N]) -> Outcome<[f32; N]> {
    let mut out = [0.0; N];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = match number(value) {
            Some(value) => value,
            None => return fail(format!("{name}: numbers expected, not {}", told(value))),
        };
    }
    Ok(out)
}

fn vectors<const N: usize>(name: &str, values: [&Dynamic; N]) -> Outcome<[Vec3; N]> {
    let mut out = [Vec3::ZERO; N];
    for (slot, value) in out.iter_mut().zip(values) {
        *slot = match vector(value) {
            Some(value) => value,
            None => return fail(format!("{name}: vec3 expected, not {}", told(value))),
        };
    }
    Ok(out)
}

/// A number, vector, colour or rotation between `a` and `b`.
fn blend(a: &Dynamic, b: &Dynamic, t: f32) -> Outcome<Dynamic> {
    if let (Some(a), Some(b)) = (number(a), number(b)) {
        return Ok(Dynamic::from(a + (b - a) * t));
    }
    if let (Some(a), Some(b)) = (a.clone().try_cast::<Quat>(), b.clone().try_cast::<Quat>()) {
        return Ok(Dynamic::from(a.slerp(b, t)));
    }
    if a.is::<Color>() || b.is::<Color>() {
        if let (Some(a), Some(b)) = (any_color(a), any_color(b)) {
            return Ok(Dynamic::from(a.mix(b, t)));
        }
    }
    let [a, b] = vectors("lerp", [a, b])?;
    Ok(Dynamic::from(a + (b - a) * t))
}

fn axis(vector: &Vec3, index: INT) -> Outcome<FLOAT> {
    match index {
        0..=2 => Ok(vector[index as usize]),
        _ => fail(format!("vec3 has parts 0, 1 and 2, not {index}")),
    }
}

pub(crate) fn register(engine: &mut Engine) {
    engine.register_type_with_name::<Vec3>("vec3");
    engine.register_type_with_name::<Quat>("quat");
    engine.register_type_with_name::<Color>("color");
    register_vector(engine);
    register_rotation(engine);
    register_color(engine);
    register_numbers(engine);
}

fn register_vector(engine: &mut Engine) {
    engine.register_fn("vec3", || Vec3::ZERO);
    engine.register_fn("vec3", |x: Dynamic, y: Dynamic, z: Dynamic| {
        numbers("vec3", [&x, &y, &z]).map(Vec3::from_array)
    });
    for (index, name) in ["x", "y", "z"].into_iter().enumerate() {
        engine.register_get(name, move |v: &mut Vec3| v[index]);
        engine.register_set(name, move |v: &mut Vec3, value: Dynamic| -> Outcome<()> {
            v[index] = numbers("vec3", [&value])?[0];
            Ok(())
        });
    }
    engine.register_indexer_get(|v: &mut Vec3, index: INT| axis(v, index));
    engine.register_indexer_set(|v: &mut Vec3, index: INT, value: Dynamic| -> Outcome<()> {
        axis(v, index)?;
        v[index as usize] = numbers("vec3", [&value])?[0];
        Ok(())
    });
    engine.register_get("length", |v: &mut Vec3| v.length());
    engine.register_get("normalized", |v: &mut Vec3| v.normalize_or_zero());
    engine.register_get("flat", |v: &mut Vec3| Vec3::new(v.x, 0.0, v.z));
    engine.register_fn("len", |_: &mut Vec3| 3 as INT);
    engine.register_fn("to_array", |v: &mut Vec3| -> Array {
        v.to_array().iter().map(|v| Dynamic::from(*v)).collect()
    });
    let text = |v: &mut Vec3| format!("({:.3}, {:.3}, {:.3})", v.x, v.y, v.z);
    engine.register_fn("to_string", text);
    engine.register_fn("to_debug", text);
    engine.register_fn("+", |a: Vec3, b: Vec3| a + b);
    engine.register_fn("-", |a: Vec3, b: Vec3| a - b);
    engine.register_fn("-", |a: Vec3| -a);
    engine.register_fn("+", |a: Vec3| a);
    engine.register_fn("*", |a: Vec3, b: Vec3| a * b);
    engine.register_fn("*", |a: Vec3, b: FLOAT| a * b);
    engine.register_fn("*", |a: Vec3, b: INT| a * b as f32);
    engine.register_fn("*", |a: FLOAT, b: Vec3| b * a);
    engine.register_fn("*", |a: INT, b: Vec3| b * a as f32);
    engine.register_fn("/", |a: Vec3, b: FLOAT| a / b);
    engine.register_fn("/", |a: Vec3, b: INT| a / b as f32);
    engine.register_fn("==", |a: Vec3, b: Vec3| a.abs_diff_eq(b, 1e-5));
    engine.register_fn("!=", |a: Vec3, b: Vec3| !a.abs_diff_eq(b, 1e-5));
    engine.register_fn("dot", |a: Dynamic, b: Dynamic| {
        vectors("dot", [&a, &b]).map(|[a, b]| a.dot(b))
    });
    engine.register_fn("cross", |a: Dynamic, b: Dynamic| {
        vectors("cross", [&a, &b]).map(|[a, b]| a.cross(b))
    });
    engine.register_fn("distance", |a: Dynamic, b: Dynamic| {
        vectors("distance", [&a, &b]).map(|[a, b]| a.distance(b))
    });
    engine.register_fn("normalize", |a: Dynamic| {
        vectors("normalize", [&a]).map(|[a]| a.normalize_or_zero())
    });
    engine.register_fn("reflect", |a: Dynamic, normal: Dynamic| {
        vectors("reflect", [&a, &normal]).map(|[a, n]| a - n * (2.0 * a.dot(n)))
    });
    engine.register_fn("project", |a: Dynamic, onto: Dynamic| {
        vectors("project", [&a, &onto])
            .map(|[a, b]| a.project_onto_normalized(b.normalize_or_zero()))
    });
    engine.register_fn("project_on_plane", |a: Dynamic, normal: Dynamic| {
        vectors("project_on_plane", [&a, &normal])
            .map(|[a, n]| a - a.project_onto_normalized(n.normalize_or_zero()))
    });
    engine.register_fn(
        "clamp_length",
        |a: Dynamic, max: Dynamic| -> Outcome<Vec3> {
            let [max] = numbers("clamp_length", [&max])?;
            vectors("clamp_length", [&a]).map(|[a]| a.clamp_length_max(max.max(0.0)))
        },
    );
}

fn register_rotation(engine: &mut Engine) {
    engine.register_fn("euler", |x: Dynamic, y: Dynamic, z: Dynamic| {
        numbers("euler", [&x, &y, &z]).map(|v| from_degrees(Vec3::from_array(v)))
    });
    engine.register_fn("euler", |angles: Dynamic| {
        vectors("euler", [&angles]).map(|[v]| from_degrees(v))
    });
    engine.register_fn(
        "angle_axis",
        |degrees: Dynamic, axis: Dynamic| -> Outcome<Quat> {
            let [degrees] = numbers("angle_axis", [&degrees])?;
            let [axis] = vectors("angle_axis", [&axis])?;
            Ok(Quat::from_axis_angle(
                axis.normalize_or(Vec3::Y),
                degrees.to_radians(),
            ))
        },
    );
    engine.register_fn("look_rotation", |direction: Dynamic| {
        vectors("look_rotation", [&direction]).map(|[v]| look_rotation(v, Vec3::Y))
    });
    engine.register_fn("look_rotation", |direction: Dynamic, up: Dynamic| {
        vectors("look_rotation", [&direction, &up]).map(|[v, up]| look_rotation(v, up))
    });
    engine.register_get("euler", |q: &mut Quat| to_degrees(*q));
    engine.register_get("inverse", |q: &mut Quat| q.inverse());
    engine.register_fn("*", |a: Quat, b: Quat| (a * b).normalize());
    engine.register_fn("*", |a: Quat, b: Vec3| a * b);
    engine.register_fn("==", |a: Quat, b: Quat| a.dot(b).abs() > 0.999_999);
    engine.register_fn("!=", |a: Quat, b: Quat| a.dot(b).abs() <= 0.999_999);
    let text = |q: &mut Quat| {
        let v = to_degrees(*q);
        format!("euler({:.2}, {:.2}, {:.2})", v.x, v.y, v.z)
    };
    engine.register_fn("to_string", text);
    engine.register_fn("to_debug", text);
    engine.register_fn(
        "slerp",
        |a: Dynamic, b: Dynamic, t: Dynamic| -> Outcome<Dynamic> {
            let [t] = numbers("slerp", [&t])?;
            blend(&a, &b, t.clamp(0.0, 1.0))
        },
    );
    // The angle between two directions or two rotations, degrees.
    engine.register_fn("angle", |a: Dynamic, b: Dynamic| -> Outcome<FLOAT> {
        if let (Some(a), Some(b)) = (a.clone().try_cast::<Quat>(), b.clone().try_cast::<Quat>()) {
            return Ok(a.angle_between(b).to_degrees());
        }
        let [a, b] = vectors("angle", [&a, &b])?;
        if a.length_squared() < 1e-12 || b.length_squared() < 1e-12 {
            return Ok(0.0);
        }
        Ok(a.angle_between(b).to_degrees())
    });
}

fn register_color(engine: &mut Engine) {
    engine.register_fn("color", |r: Dynamic, g: Dynamic, b: Dynamic| {
        numbers("color", [&r, &g, &b]).map(|[r, g, b]| Color::plain([r, g, b, 1.0]))
    });
    engine.register_fn("color", |r: Dynamic, g: Dynamic, b: Dynamic, a: Dynamic| {
        numbers("color", [&r, &g, &b, &a]).map(Color::plain)
    });
    engine.register_fn("color", |hex: ImmutableString| -> Outcome<Color> {
        match any_color(&Dynamic::from(hex)) {
            Some(color) => Ok(color),
            None => fail("color(\"#rrggbb\") expected"),
        }
    });
    // Hue, saturation and brightness, 0…1.
    engine.register_fn("hsv", |h: Dynamic, s: Dynamic, v: Dynamic| {
        numbers("hsv", [&h, &s, &v]).map(|[h, s, v]| {
            let part = |n: f32| {
                let k = (n + h.rem_euclid(1.0) * 6.0) % 6.0;
                v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
            };
            Color::plain([part(5.0), part(3.0), part(1.0), 1.0])
        })
    });
    for (index, name) in ["r", "g", "b", "a"].into_iter().enumerate() {
        engine.register_get(name, move |c: &mut Color| c.0[index]);
        engine.register_set(name, move |c: &mut Color, value: Dynamic| -> Outcome<()> {
            c.0[index] = numbers("color", [&value])?[0];
            Ok(())
        });
    }
    let part = |index: INT| {
        usize::try_from(index)
            .ok()
            .filter(|at| *at < 4)
            .map_or_else(|| fail("color has parts 0…3"), Ok)
    };
    engine.register_indexer_get(move |c: &mut Color, index: INT| part(index).map(|at| c.0[at]));
    engine.register_indexer_set(
        move |c: &mut Color, index: INT, value: Dynamic| -> Outcome<()> {
            c.0[part(index)?] = numbers("color", [&value])?[0];
            Ok(())
        },
    );
    engine.register_fn("len", |_: &mut Color| 4 as INT);
    engine.register_fn("*", |a: Color, b: FLOAT| {
        Color([a.0[0] * b, a.0[1] * b, a.0[2] * b, a.0[3]], a.1)
    });
    engine.register_fn("==", |a: Color, b: Color| a == b);
    engine.register_fn("!=", |a: Color, b: Color| a != b);
    let text = |c: &mut Color| {
        let [r, g, b, a] = c.0;
        format!("color({r:.3}, {g:.3}, {b:.3}, {a:.3})")
    };
    engine.register_fn("to_string", text);
    engine.register_fn("to_debug", text);
}

fn register_numbers(engine: &mut Engine) {
    engine.register_fn(
        "lerp",
        |a: Dynamic, b: Dynamic, t: Dynamic| -> Outcome<Dynamic> {
            let [t] = numbers("lerp", [&t])?;
            blend(&a, &b, t.clamp(0.0, 1.0))
        },
    );
    engine.register_fn("inverse_lerp", |a: Dynamic, b: Dynamic, value: Dynamic| {
        numbers("inverse_lerp", [&a, &b, &value]).map(|[a, b, v]| {
            if a == b {
                0.0
            } else {
                ((v - a) / (b - a)).clamp(0.0, 1.0)
            }
        })
    });
    engine.register_fn(
        "remap",
        |value: Dynamic, a: Dynamic, b: Dynamic, c: Dynamic, d: Dynamic| {
            numbers("remap", [&value, &a, &b, &c, &d]).map(|[v, a, b, c, d]| {
                if a == b {
                    c
                } else {
                    c + (d - c) * (v - a) / (b - a)
                }
            })
        },
    );
    engine.register_fn(
        "clamp",
        |value: Dynamic, min: Dynamic, max: Dynamic| -> Outcome<Dynamic> {
            if let (Ok(value), Ok(min), Ok(max)) = (value.as_int(), min.as_int(), max.as_int()) {
                return Ok(Dynamic::from(value.min(max).max(min)));
            }
            let [value, min, max] = numbers("clamp", [&value, &min, &max])?;
            Ok(Dynamic::from(value.min(max).max(min)))
        },
    );
    engine.register_fn("clamp01", |value: Dynamic| {
        numbers("clamp01", [&value]).map(|[v]| v.clamp(0.0, 1.0))
    });
    // Numbers, vectors (by distance) and rotations (by degrees).
    engine.register_fn(
        "move_towards",
        |from: Dynamic, to: Dynamic, by: Dynamic| -> Outcome<Dynamic> {
            let [by] = numbers("move_towards", [&by])?;
            if let (Some(from), Some(to)) = (number(&from), number(&to)) {
                return Ok(Dynamic::from(step(from, to, by)));
            }
            if let (Some(from), Some(to)) = (
                from.clone().try_cast::<Quat>(),
                to.clone().try_cast::<Quat>(),
            ) {
                let angle = from.angle_between(to).to_degrees();
                let t = if angle <= by { 1.0 } else { by / angle };
                return Ok(Dynamic::from(from.slerp(to, t)));
            }
            let [from, to] = vectors("move_towards", [&from, &to])?;
            let distance = from.distance(to);
            Ok(Dynamic::from(if distance <= by || distance < 1e-9 {
                to
            } else {
                from + (to - from) * (by / distance)
            }))
        },
    );
    engine.register_fn("delta_angle", |a: Dynamic, b: Dynamic| {
        numbers("delta_angle", [&a, &b]).map(|[a, b]| delta_angle(a, b))
    });
    engine.register_fn("lerp_angle", |a: Dynamic, b: Dynamic, t: Dynamic| {
        numbers("lerp_angle", [&a, &b, &t])
            .map(|[a, b, t]| a + delta_angle(a, b) * t.clamp(0.0, 1.0))
    });
    engine.register_fn(
        "move_towards_angle",
        |a: Dynamic, b: Dynamic, by: Dynamic| {
            numbers("move_towards_angle", [&a, &b, &by]).map(|[a, b, by]| {
                let delta = delta_angle(a, b);
                step(a, a + delta, by)
            })
        },
    );
    engine.register_fn("smoothstep", |a: Dynamic, b: Dynamic, value: Dynamic| {
        numbers("smoothstep", [&a, &b, &value]).map(|[a, b, v]| {
            let t = if a == b {
                0.0
            } else {
                ((v - a) / (b - a)).clamp(0.0, 1.0)
            };
            t * t * (3.0 - 2.0 * t)
        })
    });
    // smooth_damp(from, to, velocity, time, dt) → [value, velocity].
    engine.register_fn(
        "smooth_damp",
        |from: Dynamic,
         to: Dynamic,
         velocity: Dynamic,
         time: Dynamic,
         dt: Dynamic|
         -> Outcome<Array> {
            let [time, dt] = numbers("smooth_damp", [&time, &dt])?;
            if dt <= 0.0 {
                return Ok(vec![from, velocity]);
            }
            if let (Some(from), Some(to), Some(velocity)) =
                (number(&from), number(&to), number(&velocity))
            {
                let (value, velocity) = smooth_damp(from, to, velocity, time, dt);
                return Ok(vec![Dynamic::from(value), Dynamic::from(velocity)]);
            }
            let [from, to] = vectors("smooth_damp", [&from, &to])?;
            let speed = vector(&velocity).unwrap_or(Vec3::ZERO);
            let (mut value, mut next) = (Vec3::ZERO, Vec3::ZERO);
            for i in 0..3 {
                (value[i], next[i]) = smooth_damp(from[i], to[i], speed[i], time, dt);
            }
            Ok(vec![Dynamic::from(value), Dynamic::from(next)])
        },
    );
    engine.register_fn("repeat", |value: Dynamic, length: Dynamic| {
        numbers("repeat", [&value, &length]).map(|[v, length]| {
            if length > 0.0 {
                v.rem_euclid(length)
            } else {
                0.0
            }
        })
    });
    engine.register_fn("ping_pong", |value: Dynamic, length: Dynamic| {
        numbers("ping_pong", [&value, &length]).map(|[v, length]| {
            if length > 0.0 {
                length - (v.rem_euclid(length * 2.0) - length).abs()
            } else {
                0.0
            }
        })
    });
    engine.register_fn("noise", |x: Dynamic, y: Dynamic| {
        numbers("noise", [&x, &y]).map(|[x, y]| noise(x, y))
    });
}

/// `ctx.fog` as scripts see it.
pub fn fog_map(fog: &axiom_core::fog::Fog) -> Dynamic {
    let [r, g, b] = fog.color;
    let entries: [(&str, Dynamic); 6] = [
        ("enabled", fog.enabled.into()),
        ("kind", fog.kind.name().into()),
        ("color", Dynamic::from(Color::plain([r, g, b, 1.0]))),
        ("density", fog.density.into()),
        ("start", fog.start.into()),
        ("end", fog.end.into()),
    ];
    let entries = entries.into_iter().map(|(key, value)| (key.into(), value));
    Dynamic::from_map(entries.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(source: &str) -> Dynamic {
        let mut engine = Engine::new();
        register(&mut engine);
        engine
            .eval::<Dynamic>(source)
            .unwrap_or_else(|error| panic!("{source}: {error}"))
    }

    fn float(source: &str) -> f32 {
        number(&eval(source)).unwrap_or_else(|| panic!("{source}: not a number"))
    }

    fn vec(source: &str) -> Vec3 {
        vector(&eval(source)).unwrap_or_else(|| panic!("{source}: not a vector"))
    }

    #[test]
    fn vectors_behave_like_values_and_like_arrays() {
        assert_eq!(
            vec("vec3(1, 2.0, 3) + vec3(1, 1, 1) * 2"),
            Vec3::new(3.0, 4.0, 5.0)
        );
        assert_eq!(
            vec("let v = vec3(1, 2, 3); v.y = 5; v[2] += 1; v"),
            Vec3::new(1.0, 5.0, 4.0)
        );
        assert_eq!(
            vec("let v = vec3(1, 0, 0); v += vec3(0, 1, 0); -v"),
            Vec3::new(-1.0, -1.0, 0.0)
        );
        assert_eq!(float("vec3(3, 4, 0).length"), 5.0);
        assert_eq!(float("distance([0, 0, 0], vec3(0, 0, 2))"), 2.0);
        assert_eq!(vec("cross(vec3(1, 0, 0), vec3(0, 1, 0))"), Vec3::Z);
        assert_eq!(
            vec("reflect(vec3(1, -1, 0), vec3(0, 1, 0))"),
            Vec3::new(1.0, 1.0, 0.0)
        );
        assert!(
            eval("vec3(1, 2, 3) == vec3(1, 2, 3) && vec3(1, 2, 3).len() == 3")
                .as_bool()
                .unwrap()
        );
    }

    #[test]
    fn rotations_turn_directions_and_blend() {
        let turned = vec("euler(0, 90, 0) * vec3(0, 0, 1)");
        assert!(turned.abs_diff_eq(Vec3::X, 1e-5), "{turned}");
        let looked = vec("look_rotation(vec3(3, 0, 0)) * vec3(0, 0, 1)");
        assert!(looked.abs_diff_eq(Vec3::X, 1e-5), "{looked}");
        for up in ["vec3(0, 5, 0)", "vec3(0, -1, 0)", "vec3(1, 2, -3)"] {
            let direction = vec(up).normalize();
            let looked = vec(&format!("look_rotation({up}) * vec3(0, 0, 1)"));
            assert!(looked.abs_diff_eq(direction, 1e-4), "{up}: {looked}");
        }
        assert!((float("slerp(euler(0,0,0), euler(0, 90, 0), 0.5).euler.y") - 45.0).abs() < 1e-3);
        assert!((float("angle(vec3(1,0,0), vec3(0,1,0))") - 90.0).abs() < 1e-3);
        assert!(
            (float("move_towards(euler(0,0,0), euler(0,90,0), 30).euler.y") - 30.0).abs() < 1e-2
        );
    }

    #[test]
    fn numbers_interpolate_wrap_and_settle() {
        assert_eq!(float("lerp(0, 10, 0.25)"), 2.5);
        assert_eq!(float("lerp(0, 10, 4)"), 10.0);
        assert_eq!(float("remap(5, 0, 10, 100, 200)"), 150.0);
        assert_eq!(eval("clamp(12, 0, 10)").as_int().unwrap(), 10);
        assert_eq!(float("move_towards(0.0, 5.0, 2.0)"), 2.0);
        assert_eq!(vec("move_towards(vec3(0,0,0), vec3(0,0,1), 5)"), Vec3::Z);
        assert_eq!(float("delta_angle(350, 10)"), 20.0);
        assert_eq!(float("move_towards_angle(350, 10, 5)"), 355.0);
        assert_eq!(float("ping_pong(3, 2)"), 1.0);
        assert_eq!(float("repeat(-1, 4)"), 3.0);
        let settled = float(
            "let x = 0.0; let v = 0.0; for i in 0..240 { let r = smooth_damp(x, 10.0, v, 0.3, 1.0/60.0); x = r[0]; v = r[1]; } x",
        );
        assert!((settled - 10.0).abs() < 0.01, "{settled}");
        for at in 0..200 {
            let value = noise(at as f32 * 0.37, at as f32 * -0.21);
            assert!((0.0..=1.0).contains(&value));
        }
        assert!((noise(3.2, 1.0) - noise(3.21, 1.0)).abs() < 0.05, "smooth");
    }

    #[test]
    fn colours_and_random_values_stay_in_range() {
        assert_eq!(color(&eval("color(\"#ff8000\")")).unwrap()[0], 1.0);
        // A code is what the screen shows: light in the world, as it is in
        // the interface; numbers are as they always were.
        let both = |code: &str| {
            let value = eval(code);
            let part = |parts: Option<[f32; 4]>| (parts.unwrap()[1] * 1000.0).round();
            (part(color(&value)), part(screen_color(&value)))
        };
        assert_eq!(both("color(\"#808080\")"), (216.0, 502.0));
        assert_eq!(both("\"#808080\""), (216.0, 502.0));
        assert_eq!(both("color(0.5, 0.5, 0.5)"), (500.0, 500.0));
        assert_eq!(
            both("lerp(color(\"#808080\"), color(\"#808080\"), 0.3)"),
            (216.0, 502.0)
        );
        // Mixed with numbers it begins with the colour it began with.
        assert_eq!(
            both("lerp(color(0.5, 0.5, 0.5), color(\"#000000\"), 0)").0,
            500.0
        );
        assert_eq!(color(&eval("hsv(0, 1, 1)")).unwrap(), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            color(&eval("lerp(color(0,0,0), color(1,1,1), 0.5)")).unwrap(),
            [0.5, 0.5, 0.5, 1.0]
        );
        let mut random = Random::new(7);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..500 {
            assert!((0.0..1.0).contains(&random.unit()));
            let value = random.integer(1, 6);
            assert!((1..=6).contains(&value));
            seen.insert(value);
            assert!((random.direction().length() - 1.0).abs() < 1e-3);
        }
        assert_eq!(seen.len(), 6);
    }
}
