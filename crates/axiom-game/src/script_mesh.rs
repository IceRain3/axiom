//! Lists of numbers and meshes as scripts have them: `floats(n)`,
//! `ints(n)`, `bytes(n)` and `ctx.create_mesh(#{ … })`.
use crate::buffers::{Buffer, Kind, Reading, Values, MAX_VALUES};
use crate::dynamic_mesh::{Colors, MeshData, MeshPart, MeshRef, MeshSource, VertexChange};
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell};
use crate::script_math::{fail, number, vector, Outcome};
use glam::Vec3;
use rhai::{Array, Dynamic, Engine, ImmutableString, Map, INT};
use std::ops::Deref;

fn told<T>(result: axiom_core::Result<T>) -> Outcome<T> {
    result.or_else(|error| fail(error.0))
}

fn whole(value: &Dynamic) -> Option<i64> {
    value.as_int().ok().or_else(|| {
        let value = value.as_float().ok()?;
        (value.fract() == 0.0).then_some(value as i64)
    })
}

/// One value for a list of a kind.
enum One {
    Byte(u8),
    Int(i32),
    Float(f32),
}

fn one(kind: Kind, value: &Dynamic) -> Outcome<One> {
    let found = match kind {
        Kind::Bytes => whole(value)
            .and_then(|v| u8::try_from(v).ok())
            .map(One::Byte),
        Kind::Ints => whole(value)
            .and_then(|v| i32::try_from(v).ok())
            .map(One::Int),
        Kind::Floats => number(value).map(One::Float),
    };
    let what = match kind {
        Kind::Bytes => "whole numbers 0 to 255",
        Kind::Ints => "whole numbers up to 2147483647",
        Kind::Floats => "finite numbers",
    };
    found.map_or_else(
        || {
            fail(format!(
                "{} hold {what}, not {}",
                kind.name(),
                match value.is_int() || value.is_float() {
                    true => value.to_string(),
                    false => value.type_name().to_owned(),
                }
            ))
        },
        Ok,
    )
}

/// Numbers and vectors of a script's array, one after another.
fn flat(kind: Kind, items: &Array) -> Outcome<Values> {
    let mut values = match kind {
        Kind::Bytes => Values::Bytes(Vec::with_capacity(items.len())),
        Kind::Ints => Values::Ints(Vec::with_capacity(items.len())),
        Kind::Floats => Values::Floats(Vec::with_capacity(items.len())),
    };
    for item in items {
        if let (Values::Floats(list), Some(point)) = (&mut values, item.read_lock::<Vec3>()) {
            list.extend(point.to_array());
            continue;
        }
        match (&mut values, one(kind, item)?) {
            (Values::Bytes(list), One::Byte(value)) => list.push(value),
            (Values::Ints(list), One::Int(value)) => list.push(value),
            (Values::Floats(list), One::Float(value)) => list.push(value),
            _ => {}
        }
    }
    Ok(values)
}

fn get(list: &mut Buffer, at: INT) -> Outcome<Dynamic> {
    let values = list.read();
    let place = usize::try_from(at).unwrap_or(usize::MAX);
    let found = match &*values {
        Values::Bytes(list) => list.get(place).map(|v| Dynamic::from(INT::from(*v))),
        Values::Ints(list) => list.get(place).map(|v| Dynamic::from(INT::from(*v))),
        Values::Floats(list) => list.get(place).map(|v| Dynamic::from(*v)),
    };
    found.map_or_else(|| outside(at, values.len()), Ok)
}

fn outside<T>(at: INT, len: usize) -> Outcome<T> {
    fail(format!("{at} is outside a list of {len} values"))
}

fn set(list: &mut Buffer, at: INT, value: Dynamic) -> Outcome<()> {
    fill(list, &value, at, 1)
}

fn fill(list: &Buffer, value: &Dynamic, from: INT, count: INT) -> Outcome<()> {
    let value = one(list.kind(), value)?;
    let len = list.len();
    let range = usize::try_from(from)
        .ok()
        .zip(usize::try_from(count).ok())
        .and_then(|(from, count)| Some(from..from.checked_add(count)?))
        .filter(|range| range.end <= len);
    let Some(range) = range else {
        return outside(from.saturating_add(count.max(1) - 1), len);
    };
    list.change(|values| match (values, value) {
        (Values::Bytes(list), One::Byte(value)) => list[range].fill(value),
        (Values::Ints(list), One::Int(value)) => list[range].fill(value),
        (Values::Floats(list), One::Float(value)) => list[range].fill(value),
        _ => {}
    });
    Ok(())
}

impl IntoIterator for Buffer {
    type Item = Dynamic;
    type IntoIter = std::vec::IntoIter<Dynamic>;

    fn into_iter(self) -> Self::IntoIter {
        let items: Vec<Dynamic> = match &*self.read() {
            Values::Bytes(list) => list.iter().map(|v| Dynamic::from(INT::from(*v))).collect(),
            Values::Ints(list) => list.iter().map(|v| Dynamic::from(INT::from(*v))).collect(),
            Values::Floats(list) => list.iter().map(|v| Dynamic::from(*v)).collect(),
        };
        items.into_iter()
    }
}

/// Numbers given for a mesh: a list as it is, or a script's array.
enum Given {
    Shared(Buffer),
    Own(Values),
}

/// They while they are read.
enum List<'a, T> {
    Shared(Reading<'a, T>),
    Own(&'a [T]),
}

impl<T> Deref for List<'_, T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        match self {
            Self::Shared(list) => list,
            Self::Own(list) => list,
        }
    }
}

impl Given {
    /// Take a value that should be a list of `kind`.
    fn new(name: &str, kind: Kind, value: &Dynamic) -> Outcome<Self> {
        if let Some(list) = value.read_lock::<Buffer>() {
            if list.kind() != kind {
                return fail(format!(
                    "{name} must be {}, not {}",
                    kind.name(),
                    list.kind().name()
                ));
            }
            return Ok(Self::Shared(list.clone()));
        }
        match value.read_lock::<Array>() {
            Some(items) => match flat(kind, &items) {
                Ok(values) => Ok(Self::Own(values)),
                Err(error) => fail(format!("{name}: {error}")),
            },
            None => fail(format!(
                "{name} must be {} or an array, not {}",
                kind.name(),
                value.type_name()
            )),
        }
    }

    fn floats(&self) -> List<'_, f32> {
        match self {
            Self::Own(Values::Floats(list)) => List::Own(list),
            Self::Shared(list) => list.floats().map_or(List::Own(&[]), List::Shared),
            _ => List::Own(&[]),
        }
    }

    fn ints(&self) -> List<'_, i32> {
        match self {
            Self::Own(Values::Ints(list)) => List::Own(list),
            Self::Shared(list) => list.ints().map_or(List::Own(&[]), List::Shared),
            _ => List::Own(&[]),
        }
    }

    fn bytes(&self) -> List<'_, u8> {
        match self {
            Self::Own(Values::Bytes(list)) => List::Own(list),
            Self::Shared(list) => list.bytes().map_or(List::Own(&[]), List::Shared),
            _ => List::Own(&[]),
        }
    }

    fn is_bytes(&self) -> bool {
        match self {
            Self::Own(values) => values.kind() == Kind::Bytes,
            Self::Shared(list) => list.kind() == Kind::Bytes,
        }
    }
}

/// The lists of vertices in a script's map.
#[derive(Default)]
struct Lists {
    vertices: Option<Given>,
    normals: Option<Given>,
    uvs: Option<Given>,
    colors: Option<Given>,
    indices: Option<Given>,
    parts: Vec<MeshPart>,
}

fn part(value: &Dynamic) -> Outcome<MeshPart> {
    let Some(map) = value.read_lock::<Map>() else {
        return fail("a part is #{ start, count, material }");
    };
    let mut part = MeshPart::default();
    for (name, value) in map.iter() {
        let place = || {
            whole(value)
                .and_then(|value| usize::try_from(value).ok())
                .map_or_else(|| fail(format!("part.{name} must be 0 or more")), Ok)
        };
        match name.as_str() {
            "start" => part.start = place()?,
            "count" => part.count = place()?,
            "material" => {
                part.material = match value.read_lock::<ImmutableString>() {
                    Some(text) => text.to_string(),
                    None if value.is_unit() => String::new(),
                    None => return fail("part.material must be the name of a material"),
                }
            }
            _ => return fail(format!("a part has start, count and material, not {name}")),
        }
    }
    Ok(part)
}

impl Lists {
    fn new(map: &Map, whole: bool) -> Outcome<Self> {
        let mut lists = Self::default();
        for (name, value) in map {
            let name = name.as_str();
            if value.is_unit() {
                continue;
            }
            let floats = || Given::new(name, Kind::Floats, value).map(Some);
            match name {
                "vertices" => lists.vertices = floats()?,
                "normals" => lists.normals = floats()?,
                "uvs" => lists.uvs = floats()?,
                "colors" => {
                    let bytes = value
                        .read_lock::<Buffer>()
                        .is_some_and(|list| list.kind() == Kind::Bytes);
                    let kind = if bytes { Kind::Bytes } else { Kind::Floats };
                    lists.colors = Some(Given::new(name, kind, value)?);
                }
                "indices" if whole => lists.indices = Some(Given::new(name, Kind::Ints, value)?),
                "parts" if whole => {
                    let Some(items) = value.read_lock::<Array>() else {
                        return fail("parts must be an array of #{ start, count, material }");
                    };
                    lists.parts = items.iter().map(part).collect::<Outcome<_>>()?;
                }
                _ if whole => {
                    return fail(format!(
                        "a mesh has vertices, normals, uvs, colors, indices and parts, not {name}"
                    ))
                }
                _ => {
                    return fail(format!(
                        "update changes vertices, normals, uvs and colors, not {name}"
                    ))
                }
            }
        }
        Ok(lists)
    }

    /// Lend the numbers to `work`.
    fn lend<R>(&self, work: impl FnOnce(MeshSource<'_>, VertexChange<'_>) -> R) -> R {
        let floats = |given: &'_ Option<Given>| given.is_some();
        let [vertices, normals, uvs] = [&self.vertices, &self.normals, &self.uvs]
            .map(|given| given.as_ref().map(Given::floats));
        let raw = self.colors.as_ref().filter(|given| given.is_bytes());
        let raw = raw.map(Given::bytes);
        let colors = self.colors.as_ref().map(Given::floats);
        let indices = self.indices.as_ref().map(Given::ints);
        let colors = match (&raw, &colors) {
            (Some(list), _) => Some(Colors::Bytes(list)),
            (None, Some(list)) => Some(Colors::Floats(list)),
            _ => None,
        };
        debug_assert_eq!(floats(&self.vertices), vertices.is_some());
        let change = VertexChange {
            vertices: vertices.as_deref(),
            normals: normals.as_deref(),
            uvs: uvs.as_deref(),
            colors,
        };
        let source = MeshSource {
            vertices: vertices.as_deref().unwrap_or_default(),
            normals: normals.as_deref(),
            uvs: uvs.as_deref(),
            colors,
            indices: indices.as_deref().unwrap_or_default(),
            parts: self.parts.clone(),
        };
        work(source, change)
    }
}

fn data(map: &Map) -> Outcome<MeshData> {
    told(Lists::new(map, true)?.lend(|source, _| MeshData::new(&source)))
}

fn place(name: &str, first: INT) -> Outcome<usize> {
    usize::try_from(first)
        .or_else(|_| fail(format!("{name}: the first one is 0 or more, not {first}")))
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    lists(engine, cell);
    engine.register_type_with_name::<MeshRef>("mesh");
    let shared = cell.clone();
    engine.register_fn(
        "create_mesh",
        move |_: &mut Ctx, map: Map| -> Outcome<MeshRef> {
            let data = data(&map)?;
            let memory = lock(&shared).memory.clone();
            told(MeshRef::new_or_empty(&memory, data))
        },
    );
    engine.register_fn("set", |mesh: &mut MeshRef, map: Map| -> Outcome<bool> {
        told(mesh.set_or_keep(data(&map)?))
    });
    engine.register_fn(
        "update",
        |mesh: &mut MeshRef, first: INT, map: Map| -> Outcome<()> {
            let first = place("update", first)?;
            told(Lists::new(&map, false)?.lend(|_, change| mesh.update(first, &change)))
        },
    );
    engine.register_fn(
        "update_indices",
        |mesh: &mut MeshRef, first: INT, indices: Dynamic| -> Outcome<()> {
            let first = place("update_indices", first)?;
            let indices = Given::new("indices", Kind::Ints, &indices)?;
            let result = mesh.update_indices(first, &indices.ints());
            told(result)
        },
    );
    engine.register_fn("free", |mesh: &mut MeshRef| mesh.free());
    engine.register_get("freed", |mesh: &mut MeshRef| mesh.data().is_none());
    engine.register_get("vertex_count", |mesh: &mut MeshRef| {
        mesh.data().map_or(0, |data| data.vertices.len() as INT)
    });
    engine.register_get("index_count", |mesh: &mut MeshRef| {
        mesh.data().map_or(0, |data| data.indices.len() as INT)
    });
    engine.register_get("bounds_min", |mesh: &mut MeshRef| {
        mesh.data().map_or(Vec3::ZERO, |data| data.min)
    });
    engine.register_get("bounds_max", |mesh: &mut MeshRef| {
        mesh.data().map_or(Vec3::ZERO, |data| data.max)
    });
    engine.register_fn("==", |a: MeshRef, b: MeshRef| a.id() == b.id());
    engine.register_fn("!=", |a: MeshRef, b: MeshRef| a.id() != b.id());
    engine.register_fn("to_string", |mesh: &mut MeshRef| match mesh.data() {
        Some(data) => format!(
            "mesh({} vertices, {} triangles)",
            data.vertices.len(),
            data.indices.len() / 3
        ),
        None => "mesh(freed)".to_owned(),
    });
}

fn lists(engine: &mut Engine, cell: &Cell) {
    engine.register_type_with_name::<Buffer>("list");
    engine.register_iterator::<Buffer>();
    for kind in [Kind::Bytes, Kind::Ints, Kind::Floats] {
        let shared = cell.clone();
        engine.register_fn(kind.name(), move |count: INT| -> Outcome<Buffer> {
            let Some(count) = usize::try_from(count).ok().filter(|v| *v <= MAX_VALUES) else {
                return fail(format!(
                    "{} hold 0 to {MAX_VALUES} values, not {count}",
                    kind.name()
                ));
            };
            let memory = lock(&shared).memory.clone();
            told(Buffer::zeros(&memory, kind, count))
        });
        let shared = cell.clone();
        engine.register_fn(kind.name(), move |items: Array| -> Outcome<Buffer> {
            let values = flat(kind, &items)?;
            let memory = lock(&shared).memory.clone();
            told(Buffer::new(&memory, values))
        });
    }
    engine.register_indexer_get(get);
    engine.register_indexer_set(set);
    engine.register_fn("len", |list: &mut Buffer| list.len() as INT);
    engine.register_get("len", |list: &mut Buffer| list.len() as INT);
    engine.register_get("kind", |list: &mut Buffer| {
        ImmutableString::from(list.kind().name())
    });
    engine.register_fn("fill", |list: &mut Buffer, value: Dynamic| {
        fill(list, &value, 0, list.len() as INT)
    });
    engine.register_fn(
        "fill",
        |list: &mut Buffer, value: Dynamic, from: INT, count: INT| fill(list, &value, from, count),
    );
    engine.register_fn("push", |list: &mut Buffer, value: Dynamic| -> Outcome<()> {
        // Looked at first: a wrong value leaves the list as it was.
        if let (Kind::Floats, Some(point)) = (list.kind(), vector(&value)) {
            let at = list.len();
            told(list.resize(at + 3))?;
            for (axis, part) in point.to_array().into_iter().enumerate() {
                fill(list, &Dynamic::from(part), (at + axis) as INT, 1)?;
            }
            return Ok(());
        }
        one(list.kind(), &value)?;
        let at = list.len();
        told(list.resize(at + 1))?;
        fill(list, &value, at as INT, 1)
    });
    engine.register_fn("append", |list: &mut Buffer, other: Buffer| {
        told(list.append(&other))
    });
    let shared = cell.clone();
    engine.register_fn(
        "append",
        move |list: &mut Buffer, items: Array| -> Outcome<()> {
            let values = flat(list.kind(), &items)?;
            let memory = lock(&shared).memory.clone();
            told(Buffer::new(&memory, values).and_then(|other| list.append(&other)))
        },
    );
    engine.register_fn("write", |list: &mut Buffer, at: INT, other: Buffer| {
        told(list.write_at(at, &other))
    });
    engine.register_fn("resize", |list: &mut Buffer, count: INT| -> Outcome<()> {
        let count = place("resize", count)?;
        told(list.resize(count))
    });
    engine.register_fn("clear", |list: &mut Buffer| told(list.resize(0)));
    let shared = cell.clone();
    engine.register_fn(
        "slice",
        move |list: &mut Buffer, from: INT, count: INT| -> Outcome<Buffer> {
            let memory = lock(&shared).memory.clone();
            told(list.slice(&memory, from, count))
        },
    );
    let shared = cell.clone();
    engine.register_fn("copy", move |list: &mut Buffer| -> Outcome<Buffer> {
        let memory = lock(&shared).memory.clone();
        told(list.slice(&memory, 0, list.len() as i64))
    });
    engine.register_fn("to_array", |list: &mut Buffer| -> Outcome<Array> {
        if list.len() > 16 * 1024 {
            return fail("an array holds at most 16384 values: take a slice first");
        }
        Ok(list.clone().into_iter().collect())
    });
    engine.register_fn("to_string", |list: &mut Buffer| {
        format!("{}({})", list.kind().name(), list.len())
    });
}
