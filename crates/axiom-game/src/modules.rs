//! Game modules: WebAssembly the author of a game writes for what is too
//! slow in Rhai. A module runs in a sandbox with a limit of memory and
//! time. It gets numbers, lists ([`crate::buffers`]) and meshes, copies
//! whole pieces of them in and out, and reaches the scene only when its
//! manifest says so. It has no files, network or clock.
//!
//! A module exports plain functions of i32, i64, f32 and f64. Lists and
//! meshes arrive as i32 handles, valid until the function returns, for the
//! imports of `axiom_game` (see [`link`]).
use crate::buffers::{Buffer, Kind, Memory, Values};
use crate::dynamic_mesh::{Colors, MeshData, MeshPart, MeshRef, MeshSource};
use crate::growth::Wanted;
use crate::jobs::Job;
use crate::script_host::{lock, Cell};
use axiom_core::{Error, Result};
use glam::Vec3;
use rhai::{Dynamic, ImmutableString, FLOAT, INT};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use wasmtime::{
    Caller, Engine, Extern, ExternType, Instance, Linker, Module, ResourceLimiter, Store,
    StoreLimits, StoreLimitsBuilder, UpdateDeadline, Val, ValType,
};

/// Largest module file.
pub const MAX_MODULE_BYTES: u64 = 32 * 1024 * 1024;
/// Most modules of a game.
pub const MAX_MODULES: usize = 64;
/// Background calls that wait or run at once.
pub const MAX_JOBS: usize = 256;
/// How often a running module is looked at.
const TICK: Duration = Duration::from_millis(2);
const SPACE: &str = "axiom_game";
const MAX_LOG_LINE: usize = 2048;

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a module may do beyond the numbers it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Read and change objects of the scene, as scripts do.
    Scene,
}

/// `<module>.wasm.json`; without the file these defaults hold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModuleSettings {
    /// Memory of the module, in MiB (1…1024).
    pub memory_mb: u32,
    /// Longest call the game waits for, in milliseconds (1…10 000).
    pub call_ms: u32,
    /// Longest call in the background (1…600 000).
    pub background_ms: u32,
    pub permissions: Vec<Permission>,
}

impl Default for ModuleSettings {
    fn default() -> Self {
        Self {
            memory_mb: 64,
            call_ms: 250,
            background_ms: 10_000,
            permissions: Vec::new(),
        }
    }
}

impl ModuleSettings {
    pub fn validate(&self) -> Result<()> {
        let fits = (1..=1024).contains(&self.memory_mb)
            && (1..=10_000).contains(&self.call_ms)
            && (1..=600_000).contains(&self.background_ms);
        if !fits {
            return Err(Error(
                "memory_mb is 1…1024, call_ms 1…10000, background_ms 1…600000".into(),
            ));
        }
        Ok(())
    }
}

/// A module as the project has it.
#[derive(Clone, Debug)]
pub struct ModuleSource {
    /// The path scripts name: `Modules/terrain.wasm`.
    pub path: String,
    pub bytes: Arc<Vec<u8>>,
    pub settings: ModuleSettings,
}

/// Something a function was given.
#[derive(Clone)]
enum Item {
    List(Buffer),
    Mesh(MeshRef),
}

/// The limits of an instance, and whether it asked for more memory.
struct Limits {
    all: StoreLimits,
    refused: bool,
}

impl ResourceLimiter for Limits {
    fn memory_growing(&mut self, now: usize, wanted: usize, most: Option<usize>) -> Called<bool> {
        let allowed = self.all.memory_growing(now, wanted, most)?;
        self.refused |= !allowed;
        Ok(allowed)
    }

    fn table_growing(&mut self, now: usize, wanted: usize, most: Option<usize>) -> Called<bool> {
        self.all.table_growing(now, wanted, most)
    }

    fn instances(&self) -> usize {
        self.all.instances()
    }

    fn memories(&self) -> usize {
        self.all.memories()
    }

    fn tables(&self) -> usize {
        self.all.tables()
    }
}

/// What a running instance reaches.
struct Guest {
    items: Vec<Item>,
    /// Lists the call wrote into, by handle.
    written: Vec<bool>,
    /// What the lists and meshes of the game take.
    memory: Memory,
    /// The parts of the mesh that is set next, by its handle.
    parts: Option<(i32, Vec<MeshPart>)>,
    /// Whether there was room for the last mesh.
    fitted: bool,
    /// The game, only during a call of a script.
    scene: Option<Cell>,
    limits: Limits,
    /// What a panic said last, in modules that tell it.
    panic: Option<String>,
    until: Instant,
    stop: Arc<AtomicBool>,
    log: Vec<String>,
}

/// An error the module itself is not to blame for its state after: it can
/// be called again.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

type Called<T> = wasmtime::Result<T>;

fn refuse<T>(text: impl Into<String>) -> Called<T> {
    Err(wasmtime::Error::new(Refused(text.into())))
}

fn told<T>(result: Result<T>) -> Called<T> {
    result.or_else(|error| refuse(error.0))
}

static CACHE: OnceLock<PathBuf> = OnceLock::new();

/// Keep compiled modules in this folder, for the next start. Call it before
/// the first module is read.
pub fn keep_compiled_in(folder: PathBuf) {
    let _ = CACHE.set(folder);
}

pub(crate) fn cache(folder: &Path) -> Option<wasmtime::Cache> {
    let mut config = wasmtime::CacheConfig::new();
    config.with_directory(folder);
    match wasmtime::Cache::new(config) {
        Ok(cache) => Some(cache),
        Err(error) => {
            eprintln!("compiled modules are not kept: {error:#}");
            None
        }
    }
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true);
        config.cache(CACHE.get().and_then(|folder| cache(folder)));
        let engine = Engine::new(&config).unwrap_or_default();
        // Modules look at the time when this moves on.
        let clock = engine.clone();
        let started = std::thread::Builder::new()
            .name("axiom-module-clock".into())
            .spawn(move || loop {
                std::thread::sleep(TICK);
                clock.increment_epoch();
            });
        if let Err(error) = started {
            eprintln!("the clock of game modules did not start: {error}");
        }
        engine
    })
}

/// Compile a module, or take the one compiled from the same bytes before.
fn compile(bytes: &Arc<Vec<u8>>) -> Result<Module> {
    static KNOWN: Mutex<Vec<(Arc<Vec<u8>>, Module)>> = Mutex::new(Vec::new());
    if let Some((_, module)) = held(&KNOWN).iter().find(|(known, _)| known == bytes) {
        return Ok(module.clone());
    }
    let module = Module::from_binary(engine(), bytes)
        .map_err(|error| Error(format!("not a WebAssembly module: {error:#}")))?;
    let mut known = held(&KNOWN);
    if known.len() >= MAX_MODULES {
        known.remove(0);
    }
    known.push((bytes.clone(), module.clone()));
    Ok(module)
}

/// The imports each permission opens.
const SCENE: [&str; 20] = [
    "object_get",
    "object_set",
    "object_get_vector",
    "object_set_vector",
    "objects_get_positions",
    "objects_set_positions",
    "scene_raycast",
    "object_set_mesh",
    "object_set_text",
    "object_find",
    "object_spawn",
    "object_copy",
    "object_destroy",
    "object_component",
    "object_component_enable",
    "object_component_read",
    "object_create",
    "scene_add",
    "scene_progress",
    "scene_unload",
];

fn item(caller: &Caller<'_, Guest>, handle: i32) -> Called<Item> {
    let place = usize::try_from(handle).ok();
    match place.and_then(|at| caller.data().items.get(at)) {
        Some(item) => Ok(item.clone()),
        None => refuse(format!("{handle} is no list or mesh of this call")),
    }
}

fn list(caller: &Caller<'_, Guest>, handle: i32) -> Called<Buffer> {
    match item(caller, handle)? {
        Item::List(list) => Ok(list),
        Item::Mesh(_) => refuse(format!("{handle} is a mesh, not a list")),
    }
}

/// The module's memory, and the bytes of `count` values at `at` in it.
fn memory<'a>(
    caller: &'a mut Caller<'_, Guest>,
    at: i32,
    count: i32,
    size: usize,
) -> Called<&'a mut [u8]> {
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
        return refuse("the module exports no memory");
    };
    let bytes = memory.data_mut(caller);
    let from = at as u32 as usize;
    let range = usize::try_from(count)
        .ok()
        .and_then(|count| Some(from..from.checked_add(count.checked_mul(size)?)?));
    match range.and_then(|range| bytes.get_mut(range)) {
        Some(bytes) => Ok(bytes),
        None => refuse(format!(
            "{count} values at {at} are outside the module's memory"
        )),
    }
}

/// A part of a list as little-endian bytes, as WebAssembly has numbers.
fn copy_out(values: &Values, range: std::ops::Range<usize>, into: &mut [u8]) {
    match values {
        Values::Bytes(list) => into.copy_from_slice(&list[range]),
        Values::Ints(list) => {
            for (into, value) in into.as_chunks_mut::<4>().0.iter_mut().zip(&list[range]) {
                *into = value.to_le_bytes();
            }
        }
        Values::Floats(list) => {
            for (into, value) in into.as_chunks_mut::<4>().0.iter_mut().zip(&list[range]) {
                *into = value.to_le_bytes();
            }
        }
    }
}

fn copy_in(values: &mut Values, range: std::ops::Range<usize>, from: &[u8]) {
    match values {
        Values::Bytes(list) => list[range].copy_from_slice(from),
        Values::Ints(list) => {
            for (value, from) in list[range].iter_mut().zip(from.as_chunks::<4>().0) {
                *value = i32::from_le_bytes(*from);
            }
        }
        Values::Floats(list) => {
            for (value, from) in list[range].iter_mut().zip(from.as_chunks::<4>().0) {
                *value = f32::from_le_bytes(*from);
            }
        }
    }
}

fn numbers<T>(bytes: &[u8], read: fn([u8; 4]) -> T) -> Vec<T> {
    bytes.as_chunks::<4>().0.iter().map(|b| read(*b)).collect()
}

fn inside(from: i32, count: i32, len: usize) -> Called<std::ops::Range<usize>> {
    let range = usize::try_from(from)
        .ok()
        .zip(usize::try_from(count).ok())
        .and_then(|(from, count)| Some(from..from.checked_add(count)?))
        .filter(|range| range.end <= len);
    range.map_or_else(
        || {
            refuse(format!(
                "{count} values from {from} are not inside a list of {len}"
            ))
        },
        Ok,
    )
}

fn text(caller: &mut Caller<'_, Guest>, at: i32, len: i32) -> Called<String> {
    if !(0..=MAX_LOG_LINE as i32).contains(&len) {
        return refuse(format!(
            "a text has at most {MAX_LOG_LINE} bytes, not {len}"
        ));
    }
    let bytes = memory(caller, at, len, 1)?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn scene(caller: &Caller<'_, Guest>) -> Called<Cell> {
    match &caller.data().scene {
        Some(cell) => Ok(cell.clone()),
        None => refuse("a function in the background does not reach the scene"),
    }
}

/// Ids of objects, eight bytes each.
fn ids(caller: &mut Caller<'_, Guest>, at: i32, count: i32) -> Called<Vec<i64>> {
    let bytes = memory(caller, at, count, 8)?;
    let ids = bytes.as_chunks::<8>().0.iter();
    Ok(ids.map(|id| i64::from_le_bytes(*id)).collect())
}

/// `count` things of `size` numbers each.
fn triples(caller: &mut Caller<'_, Guest>, at: i32, count: i32, size: i32) -> Called<Vec<f32>> {
    let Some(all) = count.checked_mul(size) else {
        return refuse(format!("{count} are too many at once"));
    };
    Ok(numbers(memory(caller, at, all, 4)?, f32::from_le_bytes))
}

/// The names asked for most, told from the others without making a text.
enum Place {
    Axis(usize),
    All,
}

fn place_key(caller: &mut Caller<'_, Guest>, at: i32, len: i32) -> Option<Place> {
    if len != 1 && len != 8 {
        return None;
    }
    match &*memory(caller, at, len, 1).ok()? {
        b"x" => Some(Place::Axis(0)),
        b"y" => Some(Place::Axis(1)),
        b"z" => Some(Place::Axis(2)),
        b"position" => Some(Place::All),
        _ => None,
    }
}

/// A property of an object, as a script reads it.
fn property(caller: &mut Caller<'_, Guest>, node: i64, at: i32, len: i32) -> Called<Dynamic> {
    let key = text(caller, at, len)?;
    let cell = scene(caller)?;
    let host = lock(&cell);
    let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
    match host.object_get(index, &key) {
        Some(value) => Ok(value),
        None => refuse(format!("objects have no {key}")),
    }
}

fn set_property(
    caller: &mut Caller<'_, Guest>,
    node: i64,
    (at, len): (i32, i32),
    value: &Dynamic,
) -> Called<()> {
    let key = text(caller, at, len)?;
    let cell = scene(caller)?;
    let mut host = lock(&cell);
    let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
    match host.object_set(index, &key, value) {
        Ok(true) => Ok(()),
        Ok(false) => refuse(format!("objects have no {key}")),
        Err(error) => refuse(error.to_string()),
    }
}

fn here(x: f32, y: f32, z: f32) -> Called<Vec3> {
    let place = Vec3::new(x, y, z);
    if !place.is_finite() || place.abs().max_element() > 1e6 {
        return refuse("the place is out of range");
    }
    Ok(place)
}

/// What entered the game: its id, -1 for none. The scripts on it run after
/// the module.
fn entered(
    host: &mut crate::script_host::Host,
    made: crate::script_math::Outcome<Option<(i64, crate::script_growth::Owed)>>,
) -> Called<i64> {
    match made {
        Ok(Some((node, owed))) => {
            host.owed.extend(owed);
            Ok(node)
        }
        Ok(None) => Ok(-1),
        Err(error) => refuse(error.to_string()),
    }
}

/// Everything a module can import from `axiom_game`.
fn link(linker: &mut Linker<Guest>) -> Called<()> {
    // Lists: whole pieces are copied between a list and the module.
    linker.func_wrap(SPACE, "list_len", |caller: Caller<'_, Guest>, of: i32| {
        list(&caller, of).map(|list| list.len() as i32)
    })?;
    // 0 bytes, 1 ints, 2 floats.
    linker.func_wrap(SPACE, "list_kind", |caller: Caller<'_, Guest>, of: i32| {
        list(&caller, of).map(|list| list.kind() as i32)
    })?;
    linker.func_wrap(
        SPACE,
        "list_read",
        |mut caller: Caller<'_, Guest>, of: i32, from: i32, count: i32, to: i32| {
            let list = list(&caller, of)?;
            let values = list.read();
            let range = inside(from, count, values.len())?;
            let into = memory(&mut caller, to, count, values.kind().size())?;
            copy_out(&values, range, into);
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "list_write",
        |mut caller: Caller<'_, Guest>, of: i32, at: i32, count: i32, from: i32| {
            let list = list(&caller, of)?;
            let range = inside(at, count, list.len())?;
            let bytes = memory(&mut caller, from, count, list.kind().size())?;
            list.change(|values| copy_in(values, range, bytes));
            caller.data_mut().written[of as usize] = true;
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "list_resize",
        |mut caller: Caller<'_, Guest>, of: i32, count: i32| {
            let list = list(&caller, of)?;
            let Ok(count) = usize::try_from(count) else {
                return refuse(format!("a list cannot have {count} values"));
            };
            told(list.resize(count))?;
            caller.data_mut().written[of as usize] = true;
            Ok(())
        },
    )?;
    for (name, read) in [
        ("memory_used", Memory::used as fn(&Memory) -> usize),
        ("memory_limit", Memory::limit),
    ] {
        linker.func_wrap(SPACE, name, move |caller: Caller<'_, Guest>| -> i64 {
            read(&caller.data().memory) as i64
        })?;
    }
    linker.func_wrap(
        SPACE,
        "mesh_parts",
        |mut caller: Caller<'_, Guest>, of: i32, parts: i32, count: i32, names: i32, size: i32| {
            let most = crate::dynamic_mesh::MAX_PARTS as i32;
            if !(0..=most).contains(&count) {
                return refuse(format!("a mesh has at most {most} parts, not {count}"));
            }
            let numbers = memory(&mut caller, parts, count * 3, 4)?;
            let numbers = self::numbers(numbers, i32::from_le_bytes);
            let names = memory(&mut caller, names, size, 1)?;
            let names = String::from_utf8_lossy(names).into_owned();
            let mut rest = names.as_str();
            let mut parts = Vec::with_capacity(numbers.len() / 3);
            for (at, part) in numbers.as_chunks::<3>().0.iter().enumerate() {
                let sizes = part.map(usize::try_from);
                let [Ok(start), Ok(count), Ok(name)] = sizes else {
                    return refuse(format!("part {at} has a number below 0"));
                };
                let Some((name, after)) = rest.split_at_checked(name) else {
                    return refuse(format!("part {at} has a name that is no text"));
                };
                rest = after;
                parts.push(MeshPart {
                    start,
                    count,
                    material: name.to_owned(),
                });
            }
            caller.data_mut().parts = Some((of, parts));
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "mesh_set",
        |mut caller: Caller<'_, Guest>,
         of: i32,
         vertices: i32,
         vertex_count: i32,
         normals: i32,
         uvs: i32,
         colors: i32,
         indices: i32,
         index_count: i32| {
            let Item::Mesh(mesh) = item(&caller, of)? else {
                return refuse(format!("{of} is a list, not a mesh"));
            };
            let parts = caller.data_mut().parts.take();
            let parts = parts.filter(|(mesh, _)| *mesh == of);
            let parts = parts.map(|(_, parts)| parts).unwrap_or_default();
            let mut floats = |at: i32, each: i32| -> Called<Vec<f32>> {
                let count = vertex_count.saturating_mul(each);
                Ok(numbers(
                    memory(&mut caller, at, count, 4)?,
                    f32::from_le_bytes,
                ))
            };
            // 0 for a list there is not.
            let positions = floats(vertices, 3)?;
            let normals = (normals != 0).then(|| floats(normals, 3)).transpose()?;
            let uvs = (uvs != 0).then(|| floats(uvs, 2)).transpose()?;
            let count = vertex_count.saturating_mul(4);
            let colors = match colors {
                0 => None,
                at => Some(memory(&mut caller, at, count, 1)?.to_vec()),
            };
            let indices = memory(&mut caller, indices, index_count, 4)?;
            let indices = numbers(indices, i32::from_le_bytes);
            let source = MeshSource {
                vertices: &positions,
                normals: normals.as_deref(),
                uvs: uvs.as_deref(),
                colors: colors.as_deref().map(Colors::Bytes),
                indices: &indices,
                parts,
            };
            let set = MeshData::new(&source).and_then(|data| mesh.set_or_keep(data));
            caller.data_mut().fitted = !matches!(set, Ok(false));
            told(set.map(|_| ()))
        },
    )?;
    // `mesh_set` answers nothing: modules built before rely on that.
    linker.func_wrap(SPACE, "mesh_fitted", |caller: Caller<'_, Guest>| {
        i32::from(caller.data().fitted)
    })?;
    linker.func_wrap(
        SPACE,
        "log",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| {
            let line = text(&mut caller, at, len)?;
            let log = &mut caller.data_mut().log;
            if log.len() < 100 {
                log.push(line);
            }
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "fail",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| -> Called<()> {
            let why = text(&mut caller, at, len)?;
            refuse(why)
        },
    )?;
    // What a panic says, before the module stops.
    linker.func_wrap(
        SPACE,
        "panic",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| {
            let len = len.min(MAX_LOG_LINE as i32);
            let said = text(&mut caller, at, len)?;
            caller.data_mut().panic = Some(said);
            Ok(())
        },
    )?;
    // The scene, by the names scripts use: object_get(id, "yaw").
    linker.func_wrap(
        SPACE,
        "object_get",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32| -> Called<f64> {
            if let Some(Place::Axis(axis)) = place_key(&mut caller, at, len) {
                let cell = scene(&caller)?;
                let host = lock(&cell);
                let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
                return Ok(f64::from(host.stage.world_of(index).w_axis[axis]));
            }
            let value = property(&mut caller, node, at, len)?;
            if let Ok(flag) = value.as_bool() {
                return Ok(f64::from(u8::from(flag)));
            }
            if let Ok(whole) = value.as_int() {
                return Ok(whole as f64);
            }
            match value.as_float() {
                Ok(number) => Ok(f64::from(number)),
                Err(kind) => refuse(format!("that is no number but {kind}")),
            }
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_set",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, value: f64| {
            if let Some(Place::Axis(axis)) = place_key(&mut caller, at, len) {
                let cell = scene(&caller)?;
                let mut host = lock(&cell);
                let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
                let set = host.set_axis(index, axis, &Dynamic::from(value as FLOAT));
                return set.or_else(|error| refuse(error.to_string()));
            }
            let flag = property(&mut caller, node, at, len).is_ok_and(|now| now.is_bool());
            let value = if flag {
                Dynamic::from(value != 0.0)
            } else {
                Dynamic::from(value as FLOAT)
            };
            set_property(&mut caller, node, (at, len), &value)
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_get_vector",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, to: i32| {
            let value = if let Some(Place::All) = place_key(&mut caller, at, len) {
                let cell = scene(&caller)?;
                let host = lock(&cell);
                let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
                host.stage.world_of(index).w_axis.truncate()
            } else {
                let value = property(&mut caller, node, at, len)?;
                let Some(value) = crate::script_math::vector(&value) else {
                    return refuse(format!("that is no vector but {}", value.type_name()));
                };
                value
            };
            let into = memory(&mut caller, to, 3, 4)?;
            for (into, part) in into.as_chunks_mut::<4>().0.iter_mut().zip(value.to_array()) {
                *into = part.to_le_bytes();
            }
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_set_vector",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, x: f32, y: f32, z: f32| {
            if let Some(Place::All) = place_key(&mut caller, at, len) {
                let cell = scene(&caller)?;
                let mut host = lock(&cell);
                let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
                let set = host.set_position(index, Vec3::new(x, y, z));
                return set.or_else(|error| refuse(error.to_string()));
            }
            let value = Dynamic::from(Vec3::new(x, y, z));
            set_property(&mut caller, node, (at, len), &value)
        },
    )?;
    // Many at once: the ids one after another, three numbers for each.
    linker.func_wrap(
        SPACE,
        "objects_get_positions",
        |mut caller: Caller<'_, Guest>, at: i32, count: i32, to: i32| {
            let ids = ids(&mut caller, at, count)?;
            let mut places = vec![0.0; ids.len() * 3];
            let cell = scene(&caller)?;
            let found = lock(&cell).positions(ids.iter().map(|id| Ok(*id)), &mut places);
            found.or_else(|error| refuse(error.to_string()))?;
            // As many as there were ids.
            let into = memory(&mut caller, to, count * 3, 4)?;
            for (into, part) in into.as_chunks_mut::<4>().0.iter_mut().zip(places) {
                *into = part.to_le_bytes();
            }
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "objects_set_positions",
        |mut caller: Caller<'_, Guest>, at: i32, count: i32, from: i32| {
            let ids = ids(&mut caller, at, count)?;
            let places = triples(&mut caller, from, count, 3)?;
            let cell = scene(&caller)?;
            let set = lock(&cell).set_positions(ids.iter().map(|id| Ok(*id)), &places);
            set.or_else(|error| refuse(error.to_string()))
        },
    )?;
    // Of each ray three numbers of its start and three of its direction; of
    // each hit the id (-1: none), the distance, the point and the normal, 40
    // bytes with four that say nothing.
    linker.func_wrap(
        SPACE,
        "scene_raycast",
        |mut caller: Caller<'_, Guest>,
         rays: i32,
         count: i32,
         distance: f32,
         ignore: i64,
         layers: i32,
         triggers: i32,
         to: i32| {
            let rays = triples(&mut caller, rays, count, 6)?;
            let mut parts = [Vec::new(), Vec::new()];
            for ray in rays.as_chunks::<6>().0 {
                parts[0].extend_from_slice(&ray[..3]);
                parts[1].extend_from_slice(&ray[3..]);
            }
            if !distance.is_finite() {
                return refuse("the length of a ray is no number");
            }
            let cell = scene(&caller)?;
            let hits = {
                let host = lock(&cell);
                let filter = host.module_filter(ignore, layers as u32, triggers != 0);
                host.raycast_many(&parts[0], &parts[1], distance, filter)
            };
            let hits = hits.or_else(|error| refuse(error.to_string()))?;
            let into = memory(&mut caller, to, count, 40)?;
            for (into, hit) in into.as_chunks_mut::<40>().0.iter_mut().zip(hits) {
                let hit = hit.unwrap_or(crate::script_host::ManyHit {
                    id: -1,
                    distance: -1.0,
                    point: [0.0; 3],
                    normal: [0.0; 3],
                });
                into[..8].copy_from_slice(&hit.id.to_le_bytes());
                let parts = [hit.distance]
                    .into_iter()
                    .chain(hit.point)
                    .chain(hit.normal);
                for (into, part) in into[8..].as_chunks_mut::<4>().0.iter_mut().zip(parts) {
                    *into = part.to_le_bytes();
                }
            }
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_set_mesh",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, mesh: i32| {
            let value = match mesh {
                -1 => Dynamic::UNIT,
                mesh => match item(&caller, mesh)? {
                    Item::Mesh(mesh) => Dynamic::from(mesh),
                    Item::List(_) => return refuse(format!("{mesh} is a list, not a mesh")),
                },
            };
            set_property(&mut caller, node, (at, len), &value)
        },
    )?;
    // The first object of that name, -1 for none.
    linker.func_wrap(
        SPACE,
        "object_find",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| -> Called<i64> {
            let name = text(&mut caller, at, len)?;
            let cell = scene(&caller)?;
            let host = lock(&cell);
            let objects = host.stage.objects.iter().enumerate();
            let mut found = objects.filter(|(index, object)| {
                object.extra_of.is_none() && object.name == name && host.stage.alive(*index)
            });
            Ok(found
                .next()
                .map_or(-1, |(_, object)| host.stage.id_of(object.node)))
        },
    )?;
    // A model, a material, a name; no text (a length of -1) is `()`.
    linker.func_wrap(
        SPACE,
        "object_set_text",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, from: i32, size: i32| {
            let value = match size {
                -1 => Dynamic::UNIT,
                size => Dynamic::from(ImmutableString::from(text(&mut caller, from, size)?)),
            };
            set_property(&mut caller, node, (at, len), &value)
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_spawn",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32, x: f32, y: f32, z: f32| {
            let path = text(&mut caller, at, len)?;
            let place = here(x, y, z)?;
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            let made = host.spawn(&Wanted::prefab(&path), Some(place), None, None);
            entered(&mut host, made)
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_copy",
        |caller: Caller<'_, Guest>, node: i64, x: f32, y: f32, z: f32| {
            let place = here(x, y, z)?;
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
            let made = host.copy_object(index, Some(place), None, None);
            entered(&mut host, made)
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_destroy",
        |caller: Caller<'_, Guest>, node: i64| {
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
            host.destroy_later(index, 0.0);
            Ok(())
        },
    )?;
    // The settings to change as JSON; a length of -1 takes it away.
    linker.func_wrap(
        SPACE,
        "object_component",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, from: i32, size: i32| {
            let name = text(&mut caller, at, len)?;
            let settings = match size {
                -1 => None,
                0 => Some(Default::default()),
                size => {
                    let settings = text(&mut caller, from, size)?;
                    let settings = serde_json::from_str(&settings);
                    Some(settings.or_else(|error| refuse(format!("{name}: {error}")))?)
                }
            };
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
            let owed = host
                .change_component(index, name.trim(), settings, false)
                .or_else(|error| refuse(error.to_string()))?;
            host.owed.extend(owed);
            Ok(())
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_component_enable",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, on: i32| {
            let name = text(&mut caller, at, len)?;
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
            let owed = host
                .enable_component(index, name.trim(), on != 0)
                .or_else(|error| refuse(error.to_string()))?;
            host.owed.extend(owed);
            Ok(())
        },
    )?;
    // The settings as JSON, written when there is room for them. Returns
    // their length, -1 when the object has no such component.
    linker.func_wrap(
        SPACE,
        "object_component_read",
        |mut caller: Caller<'_, Guest>, node: i64, at: i32, len: i32, to: i32, room: i32| {
            let name = text(&mut caller, at, len)?;
            let cell = scene(&caller)?;
            let settings = {
                let host = lock(&cell);
                let index = host.at(node).or_else(|error| refuse(error.to_string()))?;
                host.component_json(index, name.trim())
                    .or_else(|error| refuse(error.to_string()))?
            };
            let Some(settings) = settings else {
                return Ok(-1);
            };
            let length = i32::try_from(settings.len()).unwrap_or(i32::MAX);
            if length <= room {
                memory(&mut caller, to, length, 1)?.copy_from_slice(settings.as_bytes());
            }
            Ok(length)
        },
    )?;
    linker.func_wrap(
        SPACE,
        "object_create",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32, x: f32, y: f32, z: f32| {
            let name = text(&mut caller, at, len)?;
            let place = here(x, y, z)?;
            let cell = scene(&caller)?;
            let made = lock(&cell).create_object(&name, Some(place), None);
            made.or_else(|error| refuse(error.to_string()))
        },
    )?;
    linker.func_wrap(
        SPACE,
        "scene_add",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32, x: f32, y: f32, z: f32| {
            let name = text(&mut caller, at, len)?;
            let place = here(x, y, z)?;
            let cell = scene(&caller)?;
            let mut host = lock(&cell);
            host.add_scene(&name, Some(place), None)
                .or_else(|error| refuse(error.to_string()))?;
            Ok(())
        },
    )?;
    // 0 to 1 while it loads, then the id of its object + 1; -1: it failed
    // or is not there.
    linker.func_wrap(
        SPACE,
        "scene_progress",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| -> Called<f64> {
            let name = text(&mut caller, at, len)?;
            let cell = scene(&caller)?;
            let host = lock(&cell);
            Ok(host.scene_progress(&name))
        },
    )?;
    linker.func_wrap(
        SPACE,
        "scene_unload",
        |mut caller: Caller<'_, Guest>, at: i32, len: i32| {
            let name = text(&mut caller, at, len)?;
            let cell = scene(&caller)?;
            lock(&cell).unload_scene(&name);
            Ok(())
        },
    )?;
    Ok(())
}

struct Running {
    store: Store<Guest>,
    instance: Instance,
}

/// A module of the running game.
pub struct GameModule {
    path: String,
    settings: ModuleSettings,
    module: Module,
    memory: Memory,
    running: Mutex<Option<Running>>,
    /// Why it does not run any more.
    stopped: Mutex<Option<String>>,
}

/// It as scripts hold it.
#[derive(Clone)]
pub(crate) struct ModuleRef(pub Arc<GameModule>);

/// The end of a call: what it gave, and what it said.
struct Finished {
    value: Dynamic,
    log: Vec<String>,
}

/// How a call failed, and whether the module can go on.
struct Failure {
    text: String,
    broken: bool,
}

impl GameModule {
    pub fn load(source: &ModuleSource, memory: &Memory) -> Result<Self> {
        let wrong = |error: Error| Error(format!("{}: {}", source.path, error.0));
        source.settings.validate().map_err(wrong)?;
        let module = compile(&source.bytes).map_err(wrong)?;
        let allowed = source.settings.permissions.contains(&Permission::Scene);
        for import in module.imports() {
            if import.module() == SPACE && SCENE.contains(&import.name()) && !allowed {
                return Err(wrong(Error(format!(
                    "it uses {}: add \"permissions\": [\"scene\"] to {}.json to let it change the scene",
                    import.name(),
                    source.path
                ))));
            }
        }
        let loaded = Self {
            path: source.path.clone(),
            settings: source.settings.clone(),
            module,
            memory: memory.clone(),
            running: Mutex::new(None),
            stopped: Mutex::new(None),
        };
        let running = loaded.begin(None, Instant::now() + loaded.longest(false));
        *held(&loaded.running) = Some(running.map_err(wrong)?);
        Ok(loaded)
    }

    fn longest(&self, background: bool) -> Duration {
        Duration::from_millis(u64::from(if background {
            self.settings.background_ms
        } else {
            self.settings.call_ms
        }))
    }

    /// A new instance: its memory is as the file has it.
    fn begin(&self, stop: Option<Arc<AtomicBool>>, until: Instant) -> Result<Running> {
        let guest = Guest {
            items: Vec::new(),
            written: Vec::new(),
            memory: self.memory.clone(),
            parts: None,
            fitted: true,
            scene: None,
            limits: Limits {
                all: StoreLimitsBuilder::new()
                    .memory_size(self.settings.memory_mb as usize * 1024 * 1024)
                    .table_elements(100_000)
                    .instances(1)
                    .memories(1)
                    .build(),
                refused: false,
            },
            panic: None,
            until,
            stop: stop.unwrap_or_default(),
            log: Vec::new(),
        };
        let mut store = Store::new(engine(), guest);
        store.limiter(|guest| &mut guest.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(|store| {
            let guest = store.data();
            if guest.stop.load(Ordering::Relaxed) || Instant::now() >= guest.until {
                return Err(wasmtime::Error::msg("out of time"));
            }
            Ok(UpdateDeadline::Continue(1))
        });
        let mut linker = Linker::new(engine());
        let failed = |error: wasmtime::Error| Error(format!("{error:#}"));
        link(&mut linker).map_err(failed)?;
        let instance = linker
            .instantiate(&mut store, &self.module)
            .map_err(failed)?;
        // Modules of some languages prepare themselves here; the SDK tells
        // of panics from then on.
        for name in ["_initialize", "axiom_start"] {
            if let Ok(prepare) = instance.get_typed_func::<(), ()>(&mut store, name) {
                prepare.call(&mut store, ()).map_err(failed)?;
            }
        }
        Ok(Running { store, instance })
    }

    /// The parameters of a function for what a script gave.
    fn arguments(
        &self,
        name: &str,
        given: &[Dynamic],
        background: bool,
    ) -> Result<(Vec<Val>, Vec<Item>)> {
        let function = self.module.get_export(name);
        let Some(ExternType::Func(function)) = function else {
            return Err(Error(format!("{} has no function {name}", self.path)));
        };
        let wanted: Vec<ValType> = function.params().collect();
        let (mut values, mut items) = (Vec::new(), Vec::new());
        for (at, value) in given.iter().enumerate() {
            let flat: Vec<Dynamic> = match value.read_lock::<Vec3>() {
                // A vector is three numbers.
                Some(vector) => vector.to_array().map(Dynamic::from).to_vec(),
                None => vec![value.clone()],
            };
            for value in flat {
                let kind = wanted.get(values.len());
                let item = value
                    .read_lock::<Buffer>()
                    .map(|list| Item::List(list.clone()))
                    .or_else(|| {
                        let mesh = value.read_lock::<MeshRef>()?;
                        Some(Item::Mesh(mesh.clone()))
                    });
                let whole = value
                    .as_int()
                    .ok()
                    .or_else(|| value.as_bool().ok().map(INT::from))
                    .or_else(|| {
                        let number = value.as_float().ok()?;
                        (number.fract() == 0.0).then_some(number as INT)
                    });
                let number = value
                    .as_float()
                    .ok()
                    .map(f64::from)
                    .or_else(|| value.as_int().ok().map(|v| v as f64));
                let converted = match (kind, item) {
                    (Some(ValType::I32), Some(item)) => {
                        let item = match item {
                            Item::List(list) if background => Item::List(
                                // The background works on a copy.
                                list.slice(&self.memory, 0, list.len() as i64)?,
                            ),
                            item => item,
                        };
                        items.push(item);
                        Some(Val::I32(items.len() as i32 - 1))
                    }
                    (Some(ValType::I32), None) => {
                        whole.and_then(|v| i32::try_from(v).ok()).map(Val::I32)
                    }
                    (Some(ValType::I64), None) => whole.map(Val::I64),
                    (Some(ValType::F32), None) => number.map(|v| Val::F32((v as f32).to_bits())),
                    (Some(ValType::F64), None) => number.map(|v| Val::F64(v.to_bits())),
                    _ => None,
                };
                let Some(converted) = converted else {
                    return Err(Error(match kind {
                        Some(kind) => format!(
                            "{name}: value {} is {}, the function wants {kind}",
                            at + 1,
                            value.type_name()
                        ),
                        None => format!("{name} takes {} values, not more", wanted.len()),
                    }));
                };
                values.push(converted);
            }
        }
        if values.len() != wanted.len() {
            return Err(Error(format!(
                "{name} takes {} values, not {}",
                wanted.len(),
                values.len()
            )));
        }
        Ok((values, items))
    }

    /// Call a function and wait for it.
    fn call(
        running: &mut Running,
        name: &str,
        values: &[Val],
        items: Vec<Item>,
        scene: Option<Cell>,
        (longest, memory_mb): (Duration, u32),
    ) -> std::result::Result<Finished, Failure> {
        let guest = running.store.data_mut();
        guest.written = vec![false; items.len()];
        guest.items = items;
        guest.scene = scene;
        guest.until = Instant::now() + longest;
        guest.panic = None;
        guest.limits.refused = false;
        running.store.set_epoch_deadline(1);
        let failed = |text: String, broken: bool| Failure { text, broken };
        let Some(function) = running.instance.get_func(&mut running.store, name) else {
            return Err(failed(format!("there is no function {name}"), false));
        };
        let count = function.ty(&running.store).results().len();
        let mut results = vec![Val::I32(0); count];
        let called = function.call(&mut running.store, values, &mut results);
        let guest = running.store.data_mut();
        // Nothing of the game stays with the module.
        guest.scene = None;
        let log = std::mem::take(&mut guest.log);
        if let Err(error) = called {
            let stopped = guest.stop.load(Ordering::Relaxed);
            let late = Instant::now() >= guest.until;
            return Err(match error.downcast_ref::<Refused>() {
                Some(refused) => failed(format!("{name}: {refused}"), false),
                None if stopped => failed(format!("{name} was cancelled"), true),
                None if late => failed(
                    format!(
                        "{name} ran longer than {} ms and was stopped",
                        longest.as_millis()
                    ),
                    true,
                ),
                None => {
                    let mut why = match guest.panic.take() {
                        Some(said) => format!("{name} panicked: {said}"),
                        None if guest.limits.refused => format!("{name} ran out of memory"),
                        None => format!("{name} broke down: {}", error.root_cause()),
                    };
                    if guest.limits.refused {
                        why +=
                            &format!("; it may take {memory_mb} MB (memory_mb in its .wasm.json)");
                    }
                    failed(why, true)
                }
            });
        }
        let value = match results.first() {
            Some(Val::I32(value)) => Dynamic::from(INT::from(*value)),
            Some(Val::I64(value)) => Dynamic::from(*value),
            Some(Val::F32(bits)) => Dynamic::from(f32::from_bits(*bits)),
            Some(Val::F64(bits)) => Dynamic::from(f64::from_bits(*bits) as FLOAT),
            _ => Dynamic::UNIT,
        };
        Ok(Finished { value, log })
    }

    /// `module.run(name, values)`: the game waits for the result.
    pub(crate) fn run(&self, cell: &Cell, name: &str, given: &[Dynamic]) -> Result<Dynamic> {
        let (values, items) = self.arguments(name, given, false)?;
        // A function that calls back into scripts cannot come here twice.
        let Ok(mut running) = self.running.try_lock() else {
            return Err(Error(format!("{} is already running", self.path)));
        };
        if let Some(reason) = &*held(&self.stopped) {
            return Err(Error(format!(
                "{} is stopped ({reason}); restart() starts it anew",
                self.path
            )));
        }
        let Some(instance) = running.as_mut() else {
            return Err(Error(format!("{} does not run", self.path)));
        };
        let scene = self
            .settings
            .permissions
            .contains(&Permission::Scene)
            .then(|| cell.clone());
        let longest = self.longest(false);
        let result = Self::call(
            instance,
            name,
            &values,
            items,
            scene,
            (longest, self.settings.memory_mb),
        );
        match result {
            Ok(finished) => {
                self.say(cell, finished.log);
                Ok(finished.value)
            }
            Err(failure) => {
                if failure.broken {
                    *running = None;
                    *held(&self.stopped) = Some(failure.text.clone());
                }
                Err(Error(format!("{}: {}", self.path, failure.text)))
            }
        }
    }

    fn say(&self, cell: &Cell, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let log = lock(cell).log.clone();
        for line in lines {
            log.push(None, &format!("{}: {line}", self.path));
        }
    }

    /// `module.restart()`: its memory as at the start.
    pub(crate) fn restart(&self) -> Result<()> {
        let Ok(mut running) = self.running.try_lock() else {
            return Err(Error(format!("{} is running", self.path)));
        };
        let until = Instant::now() + self.longest(false);
        *running = Some(self.begin(None, until)?);
        *held(&self.stopped) = None;
        Ok(())
    }

    pub(crate) fn stopped(&self) -> bool {
        held(&self.stopped).is_some()
    }
}

/// How a background call stands.
enum Standing {
    Waits,
    Done(Dynamic),
    Failed(String),
}

struct JobState {
    standing: Mutex<Standing>,
    stop: Arc<AtomicBool>,
}

/// `module.start(…)` as scripts hold it.
#[derive(Clone)]
pub(crate) struct JobRef(Arc<JobState>);

impl JobRef {
    pub fn done(&self) -> bool {
        !matches!(*held(&self.0.standing), Standing::Waits)
    }

    pub fn result(&self) -> Dynamic {
        match &*held(&self.0.standing) {
            Standing::Done(value) => value.clone(),
            _ => Dynamic::UNIT,
        }
    }

    pub fn error(&self) -> Dynamic {
        match &*held(&self.0.standing) {
            Standing::Failed(text) => Dynamic::from(ImmutableString::from(text)),
            _ => Dynamic::UNIT,
        }
    }

    pub fn cancel(&self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

/// What a background call hands over: its value, what it said, and the
/// lists it wrote.
struct Work {
    value: Dynamic,
    log: Vec<String>,
    lists: Vec<(usize, Values)>,
}

/// A background call the game waits for.
pub(crate) struct Waiting {
    job: Job<Work>,
    state: JobRef,
    module: Arc<GameModule>,
    /// The lists of the script, by handle, to write into.
    lists: HashMap<usize, Buffer>,
    /// The script and the function to call with the result.
    pub then: Option<(usize, String)>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        // A game that ended waits for nothing.
        self.state.cancel();
    }
}

/// `module.start(name, values)`: run on another thread, on an instance and
/// copies of the lists of its own.
pub(crate) fn start(
    module: &Arc<GameModule>,
    name: &str,
    given: &[Dynamic],
    then: Option<(usize, String)>,
) -> Result<(JobRef, Waiting)> {
    let (values, items) = module.arguments(name, given, true)?;
    let mut lists = HashMap::new();
    let mut handle = 0;
    for value in given {
        if let Some(list) = value.read_lock::<Buffer>() {
            lists.insert(handle, list.clone());
            handle += 1;
        } else if value.is::<MeshRef>() {
            handle += 1;
        }
    }
    let stop = Arc::new(AtomicBool::new(false));
    let state = JobRef(Arc::new(JobState {
        standing: Mutex::new(Standing::Waits),
        stop: stop.clone(),
    }));
    let (work, name) = (module.clone(), name.to_owned());
    let job = Job::start_for_game(move || {
        let longest = work.longest(true);
        let mut running = work.begin(Some(stop), Instant::now() + longest)?;
        let finished = GameModule::call(
            &mut running,
            &name,
            &values,
            items,
            None,
            (longest, work.settings.memory_mb),
        )
        .map_err(|failure| Error(format!("{}: {}", work.path, failure.text)))?;
        let guest = running.store.data();
        let written = guest.items.iter().zip(&guest.written).enumerate();
        let lists = written
            .filter_map(|(at, (item, written))| match item {
                Item::List(list) if *written => Some((at, list.read().clone())),
                _ => None,
            })
            .collect();
        Ok(Work {
            value: finished.value,
            log: finished.log,
            lists,
        })
    });
    let waiting = Waiting {
        job,
        state: state.clone(),
        module: module.clone(),
        lists,
        then,
    };
    Ok((state, waiting))
}

impl Waiting {
    pub fn settle(&self) {
        self.job.settle();
    }

    /// Take the result in when it is there: the lists get their new values,
    /// the job is done. Gives an error nobody asked about.
    pub fn finish(&self, cell: &Cell) -> Option<Option<String>> {
        let result = self.job.take()?;
        let result = result.and_then(|work| {
            for (at, values) in work.lists {
                if let Some(list) = self.lists.get(&at) {
                    list.replace(values)?;
                }
            }
            self.module.say(cell, work.log);
            Ok(work.value)
        });
        let (standing, error) = match result {
            Ok(value) => (Standing::Done(value), None),
            Err(error) => (Standing::Failed(error.0.clone()), Some(error.0)),
        };
        *held(&self.state.0.standing) = standing;
        Some(error)
    }

    pub fn value(&self) -> Dynamic {
        self.state.result()
    }
}

const _: () = {
    // The numbers modules know the kinds by.
    assert!(Kind::Bytes as i32 == 0 && Kind::Ints as i32 == 1 && Kind::Floats as i32 == 2);
};
