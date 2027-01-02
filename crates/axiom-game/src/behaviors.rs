//! Script components (Rhai): compiling, the lifecycle and the calls. What
//! scripts can do is in [`crate::script_api`]; there is no file system,
//! network or process access.
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell, Frame, Host, HostRequest, ObjectContacts, OneShot, Timer};
use crate::script_math::{fail, number, Color, Outcome};
use crate::stage::own_id;
use crate::stage::Stage;
use axiom_core::{Error, Result};
use axiom_physics::contacts::{ContactConfig, ContactPhase, ContactTracker};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_scene::Scene;
use glam::{Quat, Vec2, Vec3};
use rhai::{Array, CallFnOptions, Dynamic, Engine, ImmutableString, Map, Scope, AST, FLOAT, INT};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError};

/// Most script components in a running scene (pooled prefabs included).
pub const MAX_SCRIPTS: usize = 8192;
/// Most script components on one object.
pub const MAX_SCRIPTS_PER_OBJECT: usize = 32;
pub const MAX_SOURCE_BYTES: usize = 256 * 1024;
/// Most operations of one call, unless the project says otherwise: a loop
/// that never ends stops the script and not the game. Rhai does some tens of
/// millions a second.
pub const MAX_OPERATIONS: u64 = 10_000_000;
/// Deepest chain of scripts calling scripts.
const MAX_NESTED_CALLS: usize = 8;
/// Entries of `ctx.state`, `ctx.fields` and `ctx.globals`, and values in
/// them all together.
pub(crate) const MAX_STATE_ENTRIES: usize = 256;
const MAX_STATE_VALUES: usize = 16 * 1024;

/// A script component: the script on an object, its place among the
/// object's scripts, whether it is enabled and its public field values.
#[derive(Clone, Debug, Default)]
pub struct ScriptSource {
    pub node: u32,
    pub path: String,
    pub source: String,
    /// Position among the object's script components.
    pub slot: usize,
    /// Unity's unchecked component: loaded and awake, but its lifecycle
    /// functions are not called until `ctx.enabled` turns it on.
    pub disabled: bool,
    /// Public field values set on this object (see [`crate::script_fields`]).
    pub fields: serde_json::Map<String, serde_json::Value>,
    /// Library scripts named by `fn uses()` (path, source), in order; their
    /// functions are added to this script's (its own win).
    pub libraries: Vec<(String, String)>,
    /// Field values of the data assets its data fields name (path → map).
    pub data: BTreeMap<String, serde_json::Value>,
}

/// Most libraries one script may use (directly or through others).
pub const MAX_LIBRARIES: usize = 16;

/// A message from `ctx.send` / `ctx.broadcast`.
#[derive(Clone)]
pub(crate) struct Message {
    /// None: every script.
    pub to: Option<u32>,
    pub function: String,
    pub value: Dynamic,
}

/// Most messages waiting at once.
pub const MAX_MESSAGES: usize = 4096;

/// A script's name: its file name without folders and `.rhai`.
pub(crate) fn script_name(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".rhai").unwrap_or(name)
}

/// Lines of `print` kept between two drains, and as many warnings and errors
/// besides. The script that wrote most loses its older ones.
pub const MAX_LOG_LINES: usize = 256;
/// Sound requests kept between two drains; older ones are dropped.
pub const MAX_SOUND_REQUESTS: usize = 256;

/// What a script asked its object's Particle System to do:
/// `ctx.play_particles = true`, `ctx.stop_particles = true` or
/// `ctx.emit_particles = N`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParticleAction {
    Play,
    Stop,
    Emit(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParticleRequest {
    pub node: u32,
    pub action: ParticleAction,
}

/// A script asked its object's Audio Source to play (`ctx.play_sound =
/// true`) or stop (`ctx.stop_sound = true`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundRequest {
    pub node: u32,
    pub play: bool,
}

/// How a script line looks in the console.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogKind {
    #[default]
    Info,
    Warning,
    Error,
    /// A failure that switched the script off for the rest of the game.
    Fault,
}

/// A line a script wrote: `print`, `debug`, `warn` or `error`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptLog {
    pub kind: LogKind,
    pub path: String,
    pub line: Option<u32>,
    pub text: String,
}

/// Collects script output; the script being called is set before each call.
#[derive(Clone, Default)]
pub(crate) struct LogSink {
    current: Arc<std::sync::Mutex<Arc<str>>>,
    lines: Arc<std::sync::Mutex<LogLines>>,
}

/// How many times lines are drained between two words on those that were
/// left out: a second or so.
const DRAINS_PER_WORD: u32 = 60;

#[derive(Default)]
struct LogLines {
    kept: std::collections::VecDeque<ScriptLog>,
    /// How many of them each script has: plain ones and those of trouble.
    counts: BTreeMap<(bool, String), usize>,
    /// What was left out of each script and not told yet.
    left_out: BTreeMap<String, usize>,
    /// Drains until it is told.
    quiet: u32,
}

impl LogLines {
    fn push(&mut self, log: ScriptLog) {
        let trouble = |log: &ScriptLog| log.kind != LogKind::Info;
        let class = trouble(&log);
        let of_class = self.counts.iter().filter(|((own, _), _)| *own == class);
        if of_class.map(|(_, count)| count).sum::<usize>() >= MAX_LOG_LINES {
            let of_class = self.counts.iter().filter(|((own, _), _)| *own == class);
            let loudest = of_class.max_by_key(|(_, count)| **count);
            let loudest = loudest.map(|((_, path), _)| path.clone());
            let loudest = loudest.unwrap_or_default();
            let mut kept = self.kept.iter();
            let oldest = kept.position(|own| trouble(own) == class && own.path == loudest);
            if let Some(oldest) = oldest {
                self.kept.remove(oldest);
            }
            if let Some(count) = self.counts.get_mut(&(class, loudest.clone())) {
                *count -= 1;
            }
            *self.left_out.entry(loudest).or_default() += 1;
        }
        *self.counts.entry((class, log.path.clone())).or_default() += 1;
        self.kept.push_back(log);
    }

    fn drain(&mut self) -> Vec<ScriptLog> {
        self.counts.clear();
        let mut lines: Vec<ScriptLog> = self.kept.drain(..).collect();
        self.quiet = self.quiet.saturating_sub(1);
        if self.quiet == 0 && !self.left_out.is_empty() {
            self.quiet = DRAINS_PER_WORD;
            let left_out = std::mem::take(&mut self.left_out).into_iter();
            lines.extend(left_out.map(|(path, count)| ScriptLog {
                kind: LogKind::Warning,
                path,
                line: None,
                text: format!(
                    "{count} lines of this script are not shown: it writes more than {MAX_LOG_LINES} in one frame; print less often"
                ),
            }));
        }
        lines
    }
}

impl LogSink {
    pub(crate) fn push(&self, line: Option<u32>, text: &str) {
        self.push_as(LogKind::Info, line, text);
    }

    pub(crate) fn push_as(&self, kind: LogKind, line: Option<u32>, text: &str) {
        let path = self
            .current
            .lock()
            .map(|path| path.to_string())
            .unwrap_or_default();
        if let Ok(mut lines) = self.lines.lock() {
            lines.push(ScriptLog {
                kind,
                path,
                line,
                text: text.chars().take(1024).collect(),
            });
        }
    }

    /// The script writing now; returns the previous one.
    fn set_current(&self, path: Arc<str>) -> Arc<str> {
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::replace(&mut *current, path)
    }

    fn drain(&self) -> Vec<ScriptLog> {
        self.lines
            .lock()
            .map(|mut lines| lines.drain())
            .unwrap_or_default()
    }
}

/// An engine to check scripts with. Making one takes long.
fn engine() -> &'static Engine {
    static ENGINE: std::sync::OnceLock<Engine> = std::sync::OnceLock::new();
    ENGINE.get_or_init(|| engine_with(&Cell::default()))
}

fn engine_with(cell: &Cell) -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(MAX_OPERATIONS)
        .set_max_call_levels(24)
        .set_max_expr_depths(64, 48)
        .set_max_functions(256)
        .set_max_variables(512)
        .set_max_string_size(64 * 1024)
        .set_max_array_size(16 * 1024)
        .set_max_map_size(4096)
        .disable_symbol("eval");
    let sink = lock(cell).log.clone();
    let debug = sink.clone();
    engine
        .on_print(move |text| sink.push(None, text))
        .on_debug(move |text, _, position| {
            // `debug("x")` receives the quoted form; show the text.
            let text = text
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .unwrap_or(text);
            debug.push(position.line().map(|line| line as u32), text)
        });
    crate::script_math::register(&mut engine);
    crate::script_fields::register(&mut engine);
    crate::script_api::register(&mut engine, cell);
    engine
}

/// Lifecycle functions a script has (each optional, like Unity's
/// MonoBehaviour messages).
#[derive(Clone, Copy, Default)]
pub(crate) struct Hooks {
    pub awake: bool,
    pub on_enable: bool,
    pub on_disable: bool,
    pub on_destroy: bool,
    pub start: bool,
    pub fixed_update: bool,
    pub update: bool,
    pub late_update: bool,
    pub frame_update: bool,
}

/// Lifecycle functions called with (ctx), in the order a tick runs them.
pub const LIFECYCLE: [&str; 9] = [
    "awake",
    "on_enable",
    "start",
    "fixed_update",
    "update",
    "late_update",
    "frame_update",
    "on_disable",
    "on_destroy",
];

/// Contact functions called with (ctx, other object id).
const CONTACT_HOOKS: [&str; 9] = [
    "on_enter",
    "on_stay",
    "on_exit",
    "on_trigger_enter",
    "on_trigger_stay",
    "on_trigger_exit",
    "on_collision_enter",
    "on_collision_stay",
    "on_collision_exit",
];

/// A script function called for an event: an `on_<event>(ctx, event)`
/// hook or an Event Trigger's `function(ctx, event)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptCall {
    pub node: u32,
    pub function: String,
    pub argument: CallArgument,
}

/// The second parameter of a called script function.
#[derive(Debug, Clone, PartialEq)]
pub enum CallArgument {
    /// An Event System event (a map).
    Event(crate::events::EventData),
    /// An action's value (`on_jump(ctx, value)`).
    Value(f32),
    /// A joined or left player (a map: index, id, device).
    Player(crate::players::PlayerView),
    /// A name: a timeline signal or a clicked UI element.
    Text(String),
    /// A UI Toggle's new value.
    Flag(bool),
    /// An object id (a clicked Button).
    Id(u32),
    /// `()`: it was given up.
    Nothing,
    /// A moment of a clip (a map: name, value, clip, time, layer, object).
    Animation(crate::animators::AnimationEvent),
}

fn argument(stage: &Stage, argument: &CallArgument) -> Dynamic {
    match argument {
        CallArgument::Event(event) => Dynamic::from(event_map(stage, event)),
        CallArgument::Value(value) => Dynamic::from(*value),
        CallArgument::Text(text) => Dynamic::from(ImmutableString::from(text.as_str())),
        CallArgument::Flag(on) => Dynamic::from(*on),
        CallArgument::Id(id) => Dynamic::from(stage.id_of(*id)),
        CallArgument::Nothing => Dynamic::UNIT,
        CallArgument::Animation(passed) => {
            use axiom_animation::model::EventValue;
            let event = &passed.event;
            let value = match &event.value {
                None => Dynamic::UNIT,
                Some(EventValue::Flag(on)) => Dynamic::from(*on),
                Some(EventValue::Number(number)) => Dynamic::from(*number as f32),
                Some(EventValue::Text(text)) => Dynamic::from(ImmutableString::from(text)),
            };
            let layer = passed.layer.clone();
            let entries = [
                ("name", Dynamic::from(ImmutableString::from(&event.name))),
                ("value", value),
                ("clip", Dynamic::from(ImmutableString::from(&passed.clip))),
                ("time", Dynamic::from(event.time)),
                ("layer", layer.map_or(Dynamic::UNIT, Dynamic::from)),
                ("object", Dynamic::from(stage.id_of(passed.node))),
            ];
            let entries = entries.into_iter().map(|(key, value)| (key.into(), value));
            Dynamic::from(entries.collect::<Map>())
        }
        CallArgument::Player(player) => {
            let mut map = Map::new();
            map.insert(
                "index".into(),
                Dynamic::from(player.index.map_or(-1, |index| index as INT)),
            );
            map.insert("id".into(), Dynamic::from(stage.id_of(player.node)));
            map.insert(
                "device".into(),
                Dynamic::from(ImmutableString::from(player.device_name())),
            );
            Dynamic::from(map)
        }
    }
}

/// An action state as script maps: values, presses and releases. Without
/// a state (a player waiting to join) every action of `names` reads zero.
pub(crate) fn action_maps(
    state: Option<&axiom_input::InputState>,
    names: &axiom_input::InputState,
    in_frame: bool,
) -> (Map, Map, Map) {
    let (mut values, mut pressed, mut released) = (Map::new(), Map::new(), Map::new());
    for (name, _) in names.iter() {
        let value = state
            .and_then(|state| {
                if !in_frame {
                    return state.action(name).ok();
                }
                let mut actions = state.frame_iter();
                actions
                    .find(|(own, _)| *own == name)
                    .map(|(_, value)| value)
            })
            .unwrap_or_default();
        values.insert(name.into(), Dynamic::from(value.value));
        pressed.insert(name.into(), Dynamic::from(value.pressed));
        released.insert(name.into(), Dynamic::from(value.released));
    }
    (values, pressed, released)
}

/// What scripts see of the event system: `ctx.hovered`, `ctx.selected`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventStatus {
    pub hovered: Option<u32>,
    pub selected: Option<u32>,
}

fn event_map(stage: &Stage, event: &crate::events::EventData) -> Map {
    let mut map = Map::new();
    let id = |node: Option<u32>| Dynamic::from(node.map_or(-1, |node| stage.id_of(node)));
    map.insert(
        "kind".into(),
        Dynamic::from(ImmutableString::from(event.kind.name())),
    );
    map.insert("button".into(), Dynamic::from(event.button as INT));
    map.insert("x".into(), Dynamic::from(event.position[0]));
    map.insert("y".into(), Dynamic::from(event.position[1]));
    map.insert("dx".into(), Dynamic::from(event.delta[0]));
    map.insert("dy".into(), Dynamic::from(event.delta[1]));
    map.insert("scroll".into(), Dynamic::from(event.scroll));
    map.insert("distance".into(), Dynamic::from(event.distance));
    map.insert(
        "point".into(),
        event.point.map_or(Dynamic::UNIT, |point| {
            Dynamic::from(Vec3::from_array(point))
        }),
    );
    map.insert("other".into(), id(event.other));
    map.insert("move_x".into(), Dynamic::from(event.direction[0] as INT));
    map.insert("move_y".into(), Dynamic::from(event.direction[1] as INT));
    map
}

/// Two-parameter functions of a script (event handlers).
fn handlers(ast: &AST) -> BTreeSet<String> {
    functions(ast, 2)
}

fn functions(ast: &AST, parameters: usize) -> BTreeSet<String> {
    ast.iter_functions()
        .filter(|function| function.params.len() == parameters)
        .map(|function| function.name.to_string())
        .collect()
}

struct Compiled {
    ast: AST,
    hooks: Hooks,
    fields: Vec<crate::script_fields::FieldSpec>,
    order: i32,
    places: Places,
}

/// What is known of a function without running it: where it repeats and what
/// it calls. Rhai forgets the line of a call that went on for too long.
struct Place {
    name: String,
    loops: Vec<usize>,
    words: BTreeSet<String>,
}

type Places = Arc<Vec<Place>>;

fn places(source: &str) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for (at, line) in source.lines().enumerate() {
        let code = line.split("//").next().unwrap_or_default();
        let mut begins = false;
        for word in code.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if std::mem::take(&mut begins) {
                places.push(Place {
                    name: word.to_owned(),
                    loops: Vec::new(),
                    words: BTreeSet::new(),
                });
                continue;
            }
            begins = word == "fn";
            let Some(place) = places.last_mut() else {
                continue;
            };
            match word {
                "loop" | "while" | "for" | "until" => place.loops.push(at + 1),
                "" => {}
                _ => {
                    place.words.insert(word.to_owned());
                }
            }
        }
    }
    places
}

/// The loops a call of `function` may be in, by function and line.
fn loops_of(places: &[Place], function: &str) -> Vec<(String, usize)> {
    let mut seen = BTreeSet::from([function.to_owned()]);
    let mut next = vec![function.to_owned()];
    let mut loops = Vec::new();
    while let Some(name) = next.pop() {
        for place in places.iter().filter(|place| place.name == name) {
            loops.extend(place.loops.iter().map(|line| (name.clone(), *line)));
            for word in &place.words {
                let known = places.iter().any(|place| place.name == *word);
                if known && seen.insert(word.clone()) {
                    next.push(word.clone());
                }
            }
        }
    }
    loops.sort_by_key(|(_, line)| *line);
    loops.dedup();
    loops
}

fn compile(engine: &Engine, source: &str) -> Result<Compiled> {
    compile_with(engine, source, &[])
}

/// Compile a script with the libraries it uses: their functions first,
/// the script's own replacing any of the same name.
fn compile_with(engine: &Engine, source: &str, libraries: &[(String, String)]) -> Result<Compiled> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error("script exceeds source byte limit".into()));
    }
    if libraries.len() > MAX_LIBRARIES {
        return Err(Error(format!(
            "a script uses at most {MAX_LIBRARIES} libraries"
        )));
    }
    let own = engine
        .compile(crate::script_state::direct(source))
        .map_err(|error| Error(error.to_string()))?;
    let mut ast = AST::empty();
    for (path, library) in libraries {
        if library.len() > MAX_SOURCE_BYTES {
            return Err(Error(format!("{path}: script exceeds source byte limit")));
        }
        let mut compiled = engine
            .compile(crate::script_state::direct(library))
            .map_err(|error| Error(format!("{path}: {error}")))?;
        compiled.clear_statements();
        ast = ast.merge(&compiled);
    }
    let mut ast = ast.merge(&own);
    let has = |name: &str, params: usize| {
        ast.iter_functions()
            .any(|f| f.name == name && f.params.len() == params)
    };
    let hooks = Hooks {
        awake: has("awake", 1),
        on_enable: has("on_enable", 1),
        on_disable: has("on_disable", 1),
        on_destroy: has("on_destroy", 1),
        start: has("start", 1),
        fixed_update: has("fixed_update", 1),
        update: has("update", 1),
        late_update: has("late_update", 1),
        frame_update: has("frame_update", 1),
    };
    // Top-level statements never run (no side effects at load).
    ast.clear_statements();
    let (fields, order) = crate::script_fields::read_info(engine, &own, source)?;
    Ok(Compiled {
        ast,
        hooks,
        fields,
        order,
        places: Arc::new(places(source)),
    })
}

/// What a script declares (public fields, execution order) and which
/// lifecycle functions and handlers it has; fails like loading would.
pub fn script_info(source: &str) -> Result<crate::script_fields::ScriptInfo> {
    let compiled = compile(engine(), source)?;
    let functions = LIFECYCLE
        .iter()
        .chain(&CONTACT_HOOKS)
        .filter(|name| {
            compiled
                .ast
                .iter_functions()
                .any(|function| function.name == **name)
        })
        .map(|name| (*name).to_owned())
        .collect();
    Ok(crate::script_fields::ScriptInfo {
        fields: compiled.fields,
        order: compiled.order,
        functions,
        handlers: handlers(&compiled.ast).into_iter().collect(),
        uses: script_uses(source)?,
    })
}

pub fn validate_source(source: &str) -> Result<()> {
    compile(engine(), source).map(|_| ())
}

/// The libraries a script names in `fn uses()` (asset paths; `.rhai` may
/// be left out), for the host to read and pass in
/// [`ScriptSource::libraries`].
pub fn script_uses(source: &str) -> Result<Vec<String>> {
    let engine = engine();
    let ast = engine
        .compile(source)
        .map_err(|error| Error(error.to_string()))?;
    if !ast
        .iter_functions()
        .any(|function| function.name == "uses" && function.params.is_empty())
    {
        return Ok(Vec::new());
    }
    let value: Dynamic = engine
        .call_fn(&mut Scope::new(), &ast, "uses", ())
        .map_err(|error| Error(format!("fn uses(): {error}")))?;
    let list = value
        .try_cast::<Array>()
        .ok_or_else(|| Error("fn uses() must return [\"Lib/Name\", ...]".into()))?;
    if list.len() > MAX_LIBRARIES {
        return Err(Error(format!(
            "a script uses at most {MAX_LIBRARIES} libraries"
        )));
    }
    list.into_iter()
        .map(|item| {
            let path = item
                .into_string()
                .map_err(|_| Error("fn uses() lists paths as text".into()))?;
            Ok(if path.ends_with(".rhai") {
                path
            } else {
                format!("{path}.rhai")
            })
        })
        .collect()
}

/// The prefabs a script may spawn (paths) and how many of each to prepare
/// at least: `fn prefabs()` returns a list `["Prefabs/Bullet"]` or a map
/// `#{ "Prefabs/Bullet": 200 }`, and paths written in the script count too.
pub fn script_prefabs(source: &str) -> Result<BTreeMap<String, usize>> {
    let full = |path: &str| {
        if path.ends_with(".aprefab") {
            path.to_owned()
        } else {
            format!("{path}.aprefab")
        }
    };
    let parts: Vec<&str> = source.split('"').collect();
    // A piece of a path that is put together names nothing by itself.
    let glued = |at: usize| {
        at > 0 && parts[at - 1].trim_end().ends_with('+')
            || parts
                .get(at + 1)
                .is_some_and(|next| next.trim_start().starts_with('+'))
    };
    let mut spawns: BTreeMap<String, usize> = parts
        .iter()
        .enumerate()
        .filter(|(at, text)| {
            text.ends_with(".aprefab")
                && text.len() <= 256
                && !text.contains('\n')
                && !text.ends_with("/.aprefab")
                && **text != ".aprefab"
                && !glued(*at)
        })
        .map(|(_, text)| ((*text).to_owned(), 0))
        .collect();
    let engine = engine();
    let ast = engine
        .compile(source)
        .map_err(|error| Error(error.to_string()))?;
    if !ast
        .iter_functions()
        .any(|function| function.name == "prefabs" && function.params.is_empty())
    {
        return Ok(spawns);
    }
    let value: Dynamic = engine
        .call_fn(&mut Scope::new(), &ast, "prefabs", ())
        .map_err(|error| Error(format!("fn prefabs(): {error}")))?;
    if let Some(map) = value.clone().try_cast::<Map>() {
        for (path, count) in map {
            let count = count
                .as_int()
                .ok()
                .and_then(|count| usize::try_from(count).ok())
                .filter(|count| *count <= MAX_POOL)
                .ok_or_else(|| {
                    Error(format!("fn prefabs(): {path} needs a number 0…{MAX_POOL}"))
                })?;
            let slot = spawns.entry(full(&path)).or_default();
            *slot = (*slot).max(count);
        }
        return Ok(spawns);
    }
    let list = value.try_cast::<Array>().ok_or_else(|| {
        Error("fn prefabs() must return [\"Prefab\", …] or #{ \"Prefab\": count }".into())
    })?;
    for path in list {
        let path = path
            .into_string()
            .map_err(|_| Error("fn prefabs() lists paths as text".into()))?;
        spawns.entry(full(&path)).or_default();
    }
    Ok(spawns)
}

/// Most instances of one prefab prepared for spawning.
pub const MAX_POOL: usize = 2000;

pub(crate) struct Instance {
    pub node: u32,
    pub slot: usize,
    pub path: String,
    /// The same, for every call.
    shown: Arc<str>,
    ast: Arc<AST>,
    places: Places,
    pub hooks: Hooks,
    /// Functions taking (ctx, value), and those taking (ctx).
    handlers: BTreeSet<String>,
    plain: BTreeSet<String>,
    /// Execution order (lower first).
    order: i32,
    authored_enabled: bool,
    pub enabled: bool,
    /// Lifecycle progress: `awake`, `on_enable` (active) and `start` done.
    pub awake: bool,
    pub active: bool,
    started: bool,
    pub destroyed: bool,
    /// Switched off by an error until its object starts again.
    faulted: bool,
    /// What others know it by: places in the list change.
    pub serial: u64,
    /// A script added it; it goes with its object or the scene's restart.
    pub added: bool,
    authored_fields: Map,
    pub fields: Map,
    pub state: Map,
    /// How many values more surely fit into `state` and `fields`; 0 when it
    /// is not known.
    pub room: [usize; 2],
}

fn next_serial() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Instance {
    /// Where it runs among the others.
    pub fn rank(&self) -> (i32, u32, usize) {
        (self.order, self.node, self.slot)
    }

    /// Whole numbers in the fields that name objects of a new instance get
    /// the ids of this use of it.
    pub fn own_references(&mut self, ids: &BTreeMap<INT, INT>) {
        fn own(value: &mut Dynamic, ids: &BTreeMap<INT, INT>) {
            if let Ok(id) = value.as_int() {
                if let Some(id) = ids.get(&id) {
                    *value = Dynamic::from(*id);
                }
            } else if value.is_array() {
                let list = value.write_lock::<rhai::Array>();
                list.into_iter()
                    .for_each(|mut list| list.iter_mut().for_each(|value| own(value, ids)));
            } else if value.is_map() {
                let map = value.write_lock::<Map>();
                map.into_iter()
                    .for_each(|mut map| map.values_mut().for_each(|value| own(value, ids)));
            }
        }
        for value in self.fields.values_mut() {
            own(value, ids);
        }
    }

    /// As when the scene starts.
    pub fn restart(&mut self) {
        if self.added && self.destroyed {
            return;
        }
        // What knew it before knew another object.
        self.serial = next_serial();
        self.awake = false;
        self.active = false;
        self.started = false;
        self.destroyed = false;
        self.faulted = false;
        self.enabled = self.authored_enabled;
        self.fields = self.authored_fields.clone();
        self.state.clear();
        self.room = [0; 2];
    }

    /// Whether the script has a function other code can call.
    pub fn has(&self, function: &str) -> bool {
        self.handlers.contains(function) || self.plain.contains(function)
    }
}

/// The phases of a tick, run for every script in execution order before
/// the next phase starts (like Unity's Awake → OnEnable → Start →
/// FixedUpdate → OnTrigger/OnCollision → events → Update → LateUpdate).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Awake,
    Enable,
    Start,
    Contacts,
    Fixed,
    Handlers,
    Timers,
    Update,
    Late,
}

const PHASES: [Phase; 9] = [
    Phase::Awake,
    Phase::Enable,
    Phase::Start,
    Phase::Contacts,
    Phase::Fixed,
    Phase::Handlers,
    Phase::Timers,
    Phase::Update,
    Phase::Late,
];

/// What outlives a scene: `ctx.globals` and saved values.
#[derive(Clone, Default)]
pub struct ScriptMemory {
    globals: Map,
    saves: crate::saves::Saves,
    net: crate::script_net::Net,
}

pub(crate) struct Behaviors {
    engine: Engine,
    /// What scripts reach; the scene and the instances are lent to it for
    /// each step.
    cell: Cell,
    pub(crate) instances: Vec<Instance>,
    /// Touching pairs (triggers included) observed for `ctx.touching`,
    /// `ctx.entered` / `ctx.exited` and the contact functions.
    contacts: ContactTracker,
    /// Input tick seen by the previous fixed step and each action's
    /// active state then.
    input_tick: Option<u64>,
    input_active: Vec<bool>,
}

/// Most touching pairs tracked for scripts.
pub const MAX_SCRIPT_CONTACTS: usize = 16_384;

/// A call a phase makes: the function, its value and the contact's other
/// object.
type PhaseCall = (Cow<'static, str>, Option<Dynamic>, Option<INT>);

impl Behaviors {
    pub(crate) fn new(scene: &Scene, sources: &[ScriptSource]) -> Result<Self> {
        let count = crate::limits::of_the_scene(sources.iter().map(|source| &source.node));
        crate::limits::check("scripts", MAX_SCRIPTS, count)?;
        let cell = Cell::default();
        let engine = engine_with(&cell);
        let known: BTreeSet<u32> = scene.document().nodes.iter().map(|node| node.id).collect();
        let mut instances: Vec<Instance> = Vec::new();
        let mut slots: BTreeMap<u32, BTreeSet<usize>> = BTreeMap::new();
        // Objects sharing a script (pooled prefabs) share its code.
        let mut compiled: BTreeMap<&str, (&ScriptSource, Arc<AST>, Compiled)> = BTreeMap::new();
        for source in sources {
            if !known.contains(&source.node) {
                return Err(Error("a script on an unknown object".into()));
            }
            let taken = slots.entry(source.node).or_default();
            if !taken.insert(source.slot) {
                return Err(Error("two scripts in one slot".into()));
            }
            if taken.len() > MAX_SCRIPTS_PER_OBJECT {
                return Err(Error(format!(
                    "at most {MAX_SCRIPTS_PER_OBJECT} scripts on one object"
                )));
            }
            let reusable = compiled
                .get(source.path.as_str())
                .is_some_and(|(known, _, _)| {
                    known.source == source.source && known.libraries == source.libraries
                });
            if !reusable {
                let script = compile_with(&engine, &source.source, &source.libraries)
                    .map_err(|error| Error(format!("{}: {error}", source.path)))?;
                compiled.insert(&source.path, (source, Arc::new(script.ast.clone()), script));
            }
            let (_, ast, script) = &compiled[source.path.as_str()];
            let fields =
                crate::script_fields::field_map(&script.fields, &source.fields, &source.data);
            instances.push(Instance {
                node: source.node,
                slot: source.slot,
                path: source.path.clone(),
                shown: source.path.as_str().into(),
                handlers: handlers(ast),
                plain: functions(ast, 1),
                ast: ast.clone(),
                places: script.places.clone(),
                hooks: script.hooks,
                order: script.order,
                authored_enabled: !source.disabled,
                enabled: !source.disabled,
                awake: false,
                active: false,
                started: false,
                destroyed: false,
                faulted: false,
                serial: next_serial(),
                added: false,
                authored_fields: fields.clone(),
                fields,
                state: Map::new(),
                room: [0; 2],
            });
        }
        // Execution order, then hierarchy id and component order.
        instances.sort_by_key(|instance| (instance.order, instance.node, instance.slot));
        Ok(Self {
            engine,
            cell,
            instances,
            contacts: ContactTracker::new(ContactConfig {
                max_pairs: MAX_SCRIPT_CONTACTS,
                include_nonresponding: true,
                tolerance: 0.01,
                ..ContactConfig::default()
            })?,
            input_tick: None,
            input_active: Vec::new(),
        })
    }

    /// Devices scripts asked to join with `ctx.join_player`.
    pub(crate) fn take_joins(&self) -> Vec<usize> {
        std::mem::take(&mut lock(&self.cell).join_requests)
    }

    /// A selection asked for with `ctx.select` in the last step.
    pub(crate) fn take_select(&self) -> Option<Option<u32>> {
        lock(&self.cell).select_request.take()
    }

    /// Whether a script on `node` has `function(ctx, event)`.
    pub(crate) fn has_handler(&self, node: u32, function: &str) -> bool {
        self.instances
            .iter()
            .any(|instance| instance.node == node && instance.handlers.contains(function))
    }

    /// Script output since the last call.
    pub(crate) fn drain_logs(&self) -> Vec<ScriptLog> {
        lock(&self.cell).log.drain()
    }

    /// Particle requests since the last call, in order.
    pub(crate) fn drain_particles(&self) -> Vec<ParticleRequest> {
        lock(&self.cell).particles.drain(..).collect()
    }

    /// Sound requests since the last call, in order.
    pub(crate) fn drain_sounds(&self) -> Vec<SoundRequest> {
        lock(&self.cell).sounds.drain(..).collect()
    }

    pub(crate) fn drain_one_shots(&self) -> Vec<OneShot> {
        lock(&self.cell).one_shots.drain(..).collect()
    }

    /// See [`crate::Game::scene_not_loaded`].
    pub(crate) fn scene_not_loaded(&self) {
        lock(&self.cell).loading = None;
    }

    pub(crate) fn drain_requests(&self) -> Vec<HostRequest> {
        std::mem::take(&mut lock(&self.cell).requests)
    }

    /// Destroy an object with its scripts' `on_destroy` in the next step.
    pub(crate) fn destroy_later(&self, node: u32) {
        let mut host = lock(&self.cell);
        if !host.destroying.contains(&node) {
            host.destroying.push(node);
        }
    }

    /// Load the game's modules; they are ready before the first tick.
    #[cfg(feature = "modules")]
    pub(crate) fn set_modules(&self, sources: &[crate::modules::ModuleSource]) -> Result<()> {
        if sources.len() > crate::modules::MAX_MODULES {
            return Err(Error(format!(
                "a game has at most {} modules",
                crate::modules::MAX_MODULES
            )));
        }
        let mut host = lock(&self.cell);
        for source in sources {
            let module = crate::modules::GameModule::load(source, &host.memory)?;
            host.modules.insert(source.path.clone(), Arc::new(module));
        }
        Ok(())
    }

    pub(crate) fn replace_clip(&self, path: &str, clip: &Arc<axiom_animation::model::ModelClip>) {
        lock(&self.cell).clips.replace(path, clip);
    }

    /// Wait for the background calls of modules.
    pub(crate) fn settle(&self) {
        let host = lock(&self.cell);
        #[cfg(feature = "modules")]
        host.jobs.iter().for_each(crate::modules::Waiting::settle);
        host.growing.iter().for_each(|build| build.job.settle());
        host.clips.settle();
    }

    pub(crate) fn set_supplier(&self, supplier: Arc<dyn crate::growth::Supplier>) {
        lock(&self.cell).supplier = Some(supplier);
    }

    pub(crate) fn set_stock(&self, stock: Vec<(String, usize)>) {
        lock(&self.cell).stock = stock;
    }

    pub(crate) fn set_preparer(&self, preparer: crate::growth::Preparer) {
        lock(&self.cell).preparer = Some(preparer);
    }

    /// Objects have their first components again: hosts are told.
    pub(crate) fn reverted(&self, nodes: &BTreeSet<u32>) {
        let mut host = lock(&self.cell);
        for &node in nodes {
            host.told_restored(node);
        }
    }

    pub(crate) fn drain_growth(&self) -> Vec<crate::growth::Growth> {
        std::mem::take(&mut lock(&self.cell).growth)
    }

    pub(crate) fn content_of(&self, nodes: &BTreeSet<u32>) -> Option<crate::growth::Content> {
        let supplier = lock(&self.cell).supplier.clone()?;
        supplier.content(nodes)
    }

    pub(crate) fn take_rest(&self) -> Vec<crate::growth::Rest> {
        std::mem::take(&mut lock(&self.cell).rest)
    }

    pub(crate) fn build_waits(&self) -> u32 {
        lock(&self.cell).build_waits
    }

    pub(crate) fn is_growing(&self) -> bool {
        !lock(&self.cell).growing.is_empty()
    }

    /// The scripts and modules of a part go to the running game.
    pub(crate) fn move_into(self, host: &mut Host) {
        host.scripts.extend(self.instances);
        #[cfg(feature = "modules")]
        for (path, module) in std::mem::take(&mut lock(&self.cell).modules) {
            host.modules.entry(path).or_insert(module);
        }
    }

    pub(crate) fn set_memory_limit(&self, bytes: usize) {
        lock(&self.cell).memory.set_limit(bytes);
    }

    /// Bytes the lists and meshes of the scripts take.
    pub(crate) fn used_memory(&self) -> usize {
        lock(&self.cell).memory.used()
    }

    #[cfg(test)]
    pub(crate) fn tell(&self, name: &str, value: &'static str) {
        let value = Dynamic::from(rhai::ImmutableString::from(value));
        lock(&self.cell).globals.insert(name.into(), value);
    }

    pub(crate) fn seed(&self, seed: u64) {
        lock(&self.cell).random = crate::script_math::Random::new(seed);
    }

    pub(crate) fn memory(&self) -> ScriptMemory {
        let host = lock(&self.cell);
        ScriptMemory {
            globals: host.globals.clone(),
            saves: host.saves.clone(),
            net: host.net.clone(),
        }
    }

    pub(crate) fn remember(&self, memory: ScriptMemory) {
        let mut host = lock(&self.cell);
        host.globals = memory.globals;
        host.globals_room = 0;
        host.saves = memory.saves;
        host.net.go_on(memory.net);
    }

    pub(crate) fn allow_network(&self, access: crate::script_net::Access, game: &str) {
        let mut host = lock(&self.cell);
        host.net.access = access;
        host.net.game = game.into();
    }

    pub(crate) fn set_saves(&self, saves: BTreeMap<String, serde_json::Value>) {
        let saves = saves.into_iter();
        self.set_saved(
            saves
                .map(|(key, value)| (key, crate::saves::Saved::Json(Arc::new(value))))
                .collect(),
        );
    }

    pub(crate) fn set_saved(&self, values: BTreeMap<String, crate::saves::Saved>) {
        lock(&self.cell).saves.values = values;
    }

    pub(crate) fn settle_saves(&self, written: Vec<crate::saves::Written>) {
        lock(&self.cell).saves.settle(written);
    }

    pub(crate) fn save_changes(&self) -> Vec<crate::saves::Change> {
        lock(&self.cell).saves.take_changes()
    }

    /// The saved values when they changed since the last call.
    pub(crate) fn changed_saves(&self) -> Option<BTreeMap<String, serde_json::Value>> {
        let mut host = lock(&self.cell);
        if !host.saves.has_changed() {
            return None;
        }
        host.saves.take_changes();
        let values = host.saves.values.iter();
        let texts = values.filter_map(|(key, value)| match value {
            crate::saves::Saved::Json(value) => Some((key.clone(), (**value).clone())),
            _ => None,
        });
        Some(texts.collect())
    }

    pub(crate) fn status(&self) -> Option<String> {
        lock(&self.cell)
            .globals
            .get("status")?
            .clone()
            .try_cast::<ImmutableString>()
            .map(|value| value.to_string())
    }

    pub(crate) fn reset(&mut self) {
        self.contacts.clear();
        self.input_tick = None;
        self.input_active.clear();
        let mut host = lock(&self.cell);
        // Saves, the log and the random numbers go on.
        *host = Host {
            log: host.log.clone(),
            random: host.random,
            saves: std::mem::take(&mut host.saves),
            // Off the network; whether it is allowed stays.
            net: crate::script_net::Net::fresh(&host.net),
            forgiving: host.forgiving,
            memory: host.memory.clone(),
            #[cfg(feature = "modules")]
            modules: std::mem::take(&mut host.modules),
            supplier: host.supplier.clone(),
            preparer: host.preparer.clone(),
            next_node: host.next_node,
            took_ids: true,
            growing: std::mem::take(&mut host.growing),
            stock: std::mem::take(&mut host.stock),
            clips: std::mem::take(&mut host.clips),
            rest: std::mem::take(&mut host.rest),
            growth: std::mem::take(&mut host.growth),
            ..Host::default()
        };
        #[cfg(feature = "modules")]
        for module in host.modules.values() {
            // It loaded before, so it loads again.
            let _ = module.restart();
        }
        for instance in &mut self.instances {
            instance.restart();
        }
    }

    /// One tick of every script. The scene is lent to the scripts and is
    /// back in `stage` afterwards, also when a script fails.
    pub(crate) fn step(
        &mut self,
        stage: &mut Stage,
        input: Vec2,
        actions: Option<&axiom_input::InputState>,
        calls: &[ScriptCall],
        status: EventStatus,
    ) -> Result<()> {
        // Action values and this tick's press/release edges, shared by
        // every script.
        // A frame samples input once but may run zero or several fixed
        // ticks: edges come from the sample on its first tick and from
        // active-state changes since the previous tick, so a press is seen
        // exactly once.
        let mut frame = Frame {
            input,
            status,
            ..Frame::default()
        };
        if let Some(actions) = actions {
            let fresh = self.input_tick != Some(actions.tick());
            self.input_tick = Some(actions.tick());
            self.input_active.resize(actions.map().actions.len(), false);
            for ((name, value), was) in actions.iter().zip(&mut self.input_active) {
                let down = (fresh && value.pressed) || (value.active && !*was);
                let up = (fresh && value.released) || (!value.active && *was);
                *was = value.active;
                frame.values.insert(name.into(), Dynamic::from(value.value));
                frame.pressed.insert(name.into(), Dynamic::from(down));
                frame.released.insert(name.into(), Dynamic::from(up));
            }
            if !stage.players.components().is_empty() {
                frame.actions = Some(actions.clone());
            }
        }
        let running = stage.dt > 0.0;
        if running {
            frame.contacts = self.sample_contacts(stage)?;
        }
        {
            let mut host = lock(&self.cell);
            host.frame = frame;
            std::mem::swap(&mut host.stage, stage);
            std::mem::swap(&mut host.scripts, &mut self.instances);
            host.net_receive();
        }
        #[cfg(feature = "modules")]
        crate::script_modules::finish_jobs(&self.cell);
        crate::nav_build::finish_builds(&self.cell);
        let result = crate::script_growth::finish_builds(&self.engine, &self.cell)
            .and_then(|()| run_phases(&self.engine, &self.cell, calls, running));
        let mut host = lock(&self.cell);
        host.net_flush();
        if let Some(text) = host.memory.warning() {
            host.log.push_as(LogKind::Warning, None, &text);
        }
        for text in host.memory.take_refused() {
            // Told once a second, however often a script tries.
            let now = host.stage.frame;
            if host.refused_at.is_none_or(|at| now < at || now >= at + 60) {
                host.refused_at = Some(now);
                host.log.push_as(LogKind::Error, None, &text);
            }
        }
        std::mem::swap(&mut host.stage, stage);
        std::mem::swap(&mut host.scripts, &mut self.instances);
        if result.is_err() {
            host.depth = 0;
            host.owed.clear();
            host.failed = None;
        }
        result.map_err(|error| Error(error_text(&error)))
    }

    /// Whether a script wants to be called in every frame.
    pub(crate) fn has_frames(&self) -> bool {
        self.instances
            .iter()
            .any(|script| script.hooks.frame_update && script.active)
    }

    /// Call `frame_update` of the running scripts, `dt` seconds after the
    /// frame before. Presses, the wheel and the mouse are those since then.
    pub(crate) fn frame(
        &mut self,
        stage: &mut Stage,
        dt: f32,
        actions: Option<&axiom_input::InputState>,
    ) -> Result<()> {
        let tick = std::mem::replace(&mut stage.dt, dt);
        stage.devices.swap_frame();
        let cell = &self.cell;
        {
            let mut host = lock(cell);
            // Edges of a tick are not those of a frame.
            let frame = &mut host.frame;
            if let Some(actions) = actions {
                let maps = action_maps(Some(actions), actions, true);
                (frame.values, frame.pressed, frame.released) = maps;
                let axis = |name: &str| {
                    let mut actions = actions.frame_iter();
                    let own = actions.find(|(own, _)| *own == name);
                    own.map_or(0.0, |(_, value)| value.value)
                };
                frame.input = Vec2::new(axis("move_x"), axis("move_z"));
                if frame.actions.is_some() {
                    frame.actions = Some(actions.clone());
                }
            } else {
                let edges = frame
                    .pressed
                    .values_mut()
                    .chain(frame.released.values_mut());
                edges.for_each(|edge| *edge = Dynamic::FALSE);
            }
            frame.between_ticks = true;
            std::mem::swap(&mut host.stage, stage);
            std::mem::swap(&mut host.scripts, &mut self.instances);
        }
        let run = || -> Outcome<()> {
            let order = lock(cell).running_order();
            for &index in order.iter() {
                let wanted = {
                    let host = lock(cell);
                    let script = &host.scripts[index];
                    script.hooks.frame_update
                        && script.enabled
                        && script.active
                        && script.started
                        && !script.destroyed
                        && !script.faulted
                        && host.stage.live(script.node).is_some()
                };
                if !wanted {
                    continue;
                }
                let called = invoke(&self.engine, cell, index, "frame_update", Vec::new(), None);
                if let Err(error) = called {
                    fault(cell, index, error)?;
                }
            }
            finish_destroyed(&self.engine, cell)
        };
        let result = run();
        let mut host = lock(cell);
        host.frame.between_ticks = false;
        std::mem::swap(&mut host.stage, stage);
        std::mem::swap(&mut host.scripts, &mut self.instances);
        if result.is_err() {
            host.depth = 0;
            host.owed.clear();
            host.failed = None;
        }
        drop(host);
        stage.dt = tick;
        stage.devices.swap_frame();
        result.map_err(|error| Error(error_text(&error)))
    }

    pub(crate) fn set_operations(&mut self, most: u64) {
        self.engine.set_max_operations(most);
    }

    /// Whether a script that fails is switched off alone, its error going to
    /// the log, instead of ending the tick with it.
    pub(crate) fn set_forgiving(&mut self, forgiving: bool) {
        lock(&self.cell).forgiving = forgiving;
    }

    /// This tick's contacts by object (a further collider's contacts
    /// belong to its object).
    fn sample_contacts(&mut self, stage: &Stage) -> Result<BTreeMap<u32, ObjectContacts>> {
        let tick = stage.world.tick();
        if self.contacts.tick().is_some_and(|previous| tick < previous) {
            self.contacts.clear();
        }
        self.contacts.sample(&stage.world)?;
        let bodies = stage.world.components().column::<Body3d>(BODY_COMPONENT)?;
        let mut contacts: BTreeMap<u32, ObjectContacts> = BTreeMap::new();
        for event in self.contacts.events() {
            let (a, b) = (event.pair.a, event.pair.b);
            let trigger = [a, b]
                .iter()
                .any(|entity| bodies.get(*entity).is_some_and(|body| body.trigger));
            // A zone carried by a lift or a character does not report it.
            let still = |entity| {
                bodies
                    .get(entity)
                    .is_none_or(|body| body.inverse_mass == 0.0)
            };
            if trigger && still(a) && still(b) && stage.related(a, b) {
                continue;
            }
            for (own, other) in [(a, b), (b, a)] {
                let (Some(object), Some(other)) = (stage.owner_of(own), stage.owner_of(other))
                else {
                    continue;
                };
                let other = stage.id_of(other);
                let mut tell = |own: u32| {
                    let lists = contacts.entry(own).or_default();
                    match event.phase {
                        ContactPhase::Begin => {
                            lists.entered.push((other, trigger));
                            lists.touching.push(other);
                        }
                        ContactPhase::Stay => {
                            lists.stayed.push((other, trigger));
                            lists.touching.push(other);
                        }
                        ContactPhase::End => lists.exited.push((other, trigger)),
                    }
                };
                tell(object);
                // The object whose Rigidbody it is hears of it as well.
                let body = axiom_physics::parts::owner(stage.world.components(), own);
                if let Some(body) = stage.owner_of(body).filter(|body| *body != object) {
                    tell(body);
                }
            }
        }
        Ok(contacts)
    }
}

/// Each phase runs for every script, in execution order, before the next
/// one starts. At time scale 0 (`running` false) contacts, `fixed_update`
/// and timers wait.
fn run_phases(engine: &Engine, cell: &Cell, events: &[ScriptCall], running: bool) -> Outcome<()> {
    {
        let mut host = lock(cell);
        let time = host.stage.time;
        let mut due = Vec::new();
        host.doomed.retain(|&(at, node)| {
            if at <= time {
                due.push(node);
            }
            at > time
        });
        host.destroying.append(&mut due);
    }
    lock(cell).tell_lost_values();
    let switches = std::mem::take(&mut lock(cell).stage.switches);
    for (node, active) in switches {
        let owed = {
            let mut host = lock(cell);
            match host
                .stage
                .live(node)
                .or_else(|| host.stage.index.get(&node).copied())
            {
                Some(index) => host.set_active(index, active)?,
                None => continue,
            }
        };
        crate::script_api::run_owed(engine, cell, owed)?;
    }
    for phase in PHASES {
        if !running && matches!(phase, Phase::Contacts | Phase::Fixed | Phase::Timers) {
            continue;
        }
        if phase == Phase::Timers {
            run_timers(engine, cell)?;
            finish_destroyed(engine, cell)?;
            continue;
        }
        let (count, delivering) = {
            let mut host = lock(cell);
            let delivering = if phase == Phase::Handlers {
                std::mem::take(&mut host.messages)
            } else {
                Vec::new()
            };
            (host.running_order(), delivering)
        };
        let mut next = 0;
        loop {
            // Under one lock to the next script that has something to do.
            let found = {
                let mut host = lock(cell);
                loop {
                    let Some(&index) = count.get(next) else {
                        break None;
                    };
                    next += 1;
                    let calls = phase_calls(&mut host, index, phase, events, &delivering);
                    if !calls.is_empty() {
                        break Some((index, calls));
                    }
                }
            };
            let Some((index, calls)) = found else {
                break;
            };
            for (at, (function, value, other)) in calls.into_iter().enumerate() {
                // An earlier call may have switched the object off.
                if at > 0 {
                    let own = &lock(cell).scripts[index];
                    let begins = matches!(phase, Phase::Enable | Phase::Awake);
                    if own.faulted || !(own.active || begins) {
                        break;
                    }
                }
                let value = value.into_iter().collect();
                if let Err(error) = invoke(engine, cell, index, &function, value, other) {
                    fault(cell, index, error)?;
                    if lock(cell).scripts[index].faulted {
                        break;
                    }
                }
            }
        }
        finish_destroyed(engine, cell)?;
    }
    Ok(())
}

/// A call of script `index` failed. In a forgiving game the script the error
/// started in is switched off and the error logged; else it is returned.
pub(crate) fn fault(cell: &Cell, index: usize, error: Box<rhai::EvalAltResult>) -> Outcome<()> {
    let mut host = lock(cell);
    if !host.forgiving {
        return Err(error);
    }
    // One that is off already failed again when `index` called it: then the
    // caller goes too, or the error would come back every tick.
    let started = host.failed.take().unwrap_or(index);
    let script = if host.scripts[started].faulted {
        index
    } else {
        started
    };
    let instance = &mut host.scripts[script];
    instance.faulted = true;
    instance.enabled = false;
    instance.active = false;
    let place = format!("{} (node {}): ", instance.path, instance.node);
    let path = instance.shown.clone();
    host.timers.retain(|timer| timer.script != script);
    let text = error_text(&error);
    let own = text.strip_prefix(&place);
    let line = own.and_then(|text| {
        let (_, after) = text.rsplit_once("(line ")?;
        after
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    let before = host.log.set_current(path);
    host.log.push_as(LogKind::Fault, line, own.unwrap_or(&text));
    host.log.set_current(before);
    Ok(())
}

/// The functions `phase` calls on script `index`, updating its lifecycle
/// progress.
fn phase_calls(
    host: &mut Host,
    index: usize,
    phase: Phase,
    events: &[ScriptCall],
    delivering: &[Message],
) -> Vec<PhaseCall> {
    let Host {
        scripts,
        stage,
        frame,
        ..
    } = host;
    let script = &mut scripts[index];
    let mut calls: Vec<PhaseCall> = Vec::new();
    let hooks = script.hooks;
    let running = script.enabled && script.active;
    // Most have nothing to do in most phases: no need to look for the object.
    let idle = match phase {
        Phase::Awake => script.awake,
        Phase::Enable => script.enabled == script.active,
        Phase::Start => !running || script.started,
        Phase::Fixed => !(running && hooks.fixed_update),
        Phase::Update => !(running && hooks.update),
        Phase::Late => !(running && hooks.late_update),
        Phase::Contacts => !(running && frame.contacts.contains_key(&script.node)),
        Phase::Handlers => !running || (events.is_empty() && delivering.is_empty()),
        Phase::Timers => true,
    };
    if idle || script.destroyed || script.faulted || stage.live(script.node).is_none() {
        return calls;
    }
    let mut call = |wanted: bool, name: &'static str| {
        if wanted {
            calls.push((name.into(), None, None));
        }
    };
    match phase {
        Phase::Awake => {
            if !std::mem::replace(&mut script.awake, true) {
                call(hooks.awake, "awake");
            }
            return calls;
        }
        Phase::Enable => {
            if script.enabled && !script.active {
                script.active = true;
                call(hooks.on_enable, "on_enable");
            } else if !script.enabled && script.active {
                script.active = false;
                call(hooks.on_disable, "on_disable");
            }
            return calls;
        }
        Phase::Start => {
            if running && !std::mem::replace(&mut script.started, true) {
                call(hooks.start, "start");
            }
            return calls;
        }
        _ if !running => return calls,
        Phase::Fixed => call(hooks.fixed_update, "fixed_update"),
        Phase::Update => call(hooks.update, "update"),
        Phase::Late => call(hooks.late_update, "late_update"),
        Phase::Contacts => {
            let Some(lists) = frame.contacts.get(&script.node) else {
                return calls;
            };
            for (list, plain, trigger, collision) in [
                (
                    &lists.entered,
                    "on_enter",
                    "on_trigger_enter",
                    "on_collision_enter",
                ),
                (
                    &lists.stayed,
                    "on_stay",
                    "on_trigger_stay",
                    "on_collision_stay",
                ),
                (
                    &lists.exited,
                    "on_exit",
                    "on_trigger_exit",
                    "on_collision_exit",
                ),
            ] {
                for &(other, is_trigger) in list {
                    let typed = if is_trigger { trigger } else { collision };
                    for name in [plain, typed] {
                        if script.handlers.contains(name) {
                            calls.push((name.into(), Some(Dynamic::from(other)), Some(other)));
                        }
                    }
                }
            }
        }
        Phase::Handlers => {
            for message in delivering {
                if message.to.is_none_or(|to| to == script.node) && script.has(&message.function) {
                    let function = message.function.clone().into();
                    calls.push((function, Some(message.value.clone()), None));
                }
            }
            for event in events.iter().filter(|event| event.node == script.node) {
                if script.handlers.contains(&event.function) {
                    calls.push((
                        event.function.clone().into(),
                        Some(argument(stage, &event.argument)),
                        None,
                    ));
                }
            }
        }
        Phase::Timers => {}
    }
    // An object spawned during this tick starts before its first call.
    if !calls.is_empty() && !std::mem::replace(&mut script.started, true) && hooks.start {
        calls.insert(0, ("start".into(), None, None));
    }
    calls
}

/// Timers that are due, the earliest first.
fn run_timers(engine: &Engine, cell: &Cell) -> Outcome<()> {
    let mut due: Vec<Timer> = {
        let mut host = lock(cell);
        let time = host.stage.time + 1e-6;
        let (due, waiting) = std::mem::take(&mut host.timers)
            .into_iter()
            .partition(|timer| timer.due <= time);
        host.timers = waiting;
        due
    };
    due.sort_by(|a, b| a.due.total_cmp(&b.due));
    for timer in due {
        {
            let mut host = lock(cell);
            let script = &host.scripts[timer.script];
            if script.destroyed || script.faulted {
                continue;
            }
            if let Some(every) = timer.every {
                let next = Timer {
                    due: timer.due + f64::from(every),
                    ..timer.clone()
                };
                host.timers.push(next);
            }
        }
        let value = match timer.step {
            Some(step) => vec![Dynamic::from(step)],
            None if timer.value.is_unit() => Vec::new(),
            None => vec![timer.value.clone()],
        };
        let result = match invoke(engine, cell, timer.script, &timer.function, value, None) {
            Ok(result) => result,
            Err(error) => {
                fault(cell, timer.script, error)?;
                continue;
            }
        };
        let (Some(step), Some(wait)) = (timer.step, number(&result)) else {
            continue;
        };
        // The routine goes on after the seconds it returned.
        let mut host = lock(cell);
        if !host.scripts[timer.script].destroyed {
            let due = host.stage.time + f64::from(wait.max(0.0)).max(1e-5);
            host.timers.push(Timer {
                due,
                step: Some(step + 1),
                ..timer
            });
        }
    }
    Ok(())
}

/// Objects destroyed by scripts: they and everything under them get
/// `on_disable` and `on_destroy`, then leave the game.
fn finish_destroyed(engine: &Engine, cell: &Cell) -> Outcome<()> {
    for _ in 0..64 {
        let nodes = std::mem::take(&mut lock(cell).destroying);
        if nodes.is_empty() {
            return Ok(());
        }
        for node in nodes {
            let (root, calls) = {
                let mut host = lock(cell);
                let Ok(root) = host.at(own_id(node)) else {
                    continue;
                };
                let gone: BTreeSet<u32> = host
                    .stage
                    .subtree(root)
                    .into_iter()
                    .map(|index| host.stage.objects[index].node)
                    .collect();
                let mut calls = Vec::new();
                for (index, script) in host.scripts.iter_mut().enumerate() {
                    if !gone.contains(&script.node) || script.destroyed {
                        continue;
                    }
                    script.destroyed = true;
                    if script.active && script.hooks.on_disable {
                        calls.push((index, "on_disable"));
                    }
                    if script.awake && script.hooks.on_destroy {
                        calls.push((index, "on_destroy"));
                    }
                    script.active = false;
                }
                let Host {
                    timers,
                    scripts,
                    doomed,
                    ..
                } = &mut *host;
                timers.retain(|timer| !scripts[timer.script].destroyed);
                doomed.retain(|(_, node)| !gone.contains(node));
                (root, calls)
            };
            crate::script_api::run_owed(engine, cell, calls)?;
            let result = lock(cell).stage.destroy(root);
            if let Err(error) = result {
                return fail(error.to_string());
            }
        }
    }
    Ok(())
}

/// Call a function of a script: `ctx`, then `arguments`. What it asked for
/// through `ctx.move` and the like is applied after it.
pub(crate) fn invoke(
    engine: &Engine,
    cell: &Cell,
    script: usize,
    function: &str,
    mut arguments: Vec<Dynamic>,
    other: Option<INT>,
) -> Outcome<Dynamic> {
    let (ast, ctx, previous) = {
        let mut host = lock(cell);
        if host.depth >= MAX_NESTED_CALLS {
            return fail("scripts call each other too deep");
        }
        host.depth += 1;
        let instance = &host.scripts[script];
        // The value is optional on both sides.
        if arguments.is_empty()
            && !instance.plain.contains(function)
            && instance.handlers.contains(function)
        {
            arguments.push(Dynamic::UNIT);
        } else if arguments.len() == 1
            && !instance.handlers.contains(function)
            && instance.plain.contains(function)
        {
            arguments.clear();
        }
        let ast = instance.ast.clone();
        let ctx = Ctx {
            script,
            node: instance.node,
            other,
            // Those of calls before, when nobody kept them.
            locals: host.locals.pop().unwrap_or_default(),
        };
        let previous = host.log.set_current(host.scripts[script].shown.clone());
        (ast, ctx, previous)
    };
    arguments.insert(0, Dynamic::from(ctx.clone()));
    let result = engine.call_fn_with_options::<Dynamic>(
        CallFnOptions::new().eval_ast(false),
        &mut Scope::new(),
        &ast,
        function,
        arguments,
    );
    let mut host = lock(cell);
    let result = result.and_then(|result| {
        let mut locals = ctx.locals.lock().unwrap_or_else(PoisonError::into_inner);
        if !locals.is_empty() {
            host.flush(script, &locals)?;
            locals.clear();
        }
        Ok(result)
    });
    host.depth = host.depth.saturating_sub(1);
    let mut locals = ctx.locals;
    if Arc::get_mut(&mut locals).is_some_and(|own| own.get_mut().is_ok_and(|own| own.is_empty())) {
        host.locals.push(locals);
    }
    let result = result.map_err(|error| {
        let own = &host.scripts[script];
        let (path, node) = (own.shown.clone(), own.node);
        let text = endless(&error, function, engine.max_operations(), &own.places)
            .unwrap_or_else(|| error_text(&error));
        // A failure inside a called script already says where it was.
        if host.failed.is_some() && text.contains(".rhai (node ") {
            text.into()
        } else {
            host.failed = Some(script);
            format!("{path} (node {node}): {text}").into()
        }
    });
    // What it caught is not a failure.
    let failed = host.failed.take().filter(|_| result.is_err());
    let owed = std::mem::take(&mut host.owed);
    // Objects it switched go through theirs, also when it failed after.
    if !owed.is_empty() && (result.is_ok() || host.forgiving) {
        drop(host);
        crate::script_api::run_owed(engine, cell, owed)?;
        host = lock(cell);
    }
    host.failed = host.failed.or(failed);
    host.log.set_current(previous);
    result
}

/// What to say when a call went on for too long: which function, where it may
/// be, what the limit is and what to do.
fn endless(
    error: &rhai::EvalAltResult,
    called: &str,
    most: u64,
    places: &[Place],
) -> Option<String> {
    use rhai::EvalAltResult::{ErrorInFunctionCall, ErrorTooManyOperations};
    let mut inner = error;
    while let ErrorInFunctionCall(_, _, next, _) = inner {
        inner = next;
    }
    if !matches!(inner, ErrorTooManyOperations(_)) {
        return None;
    }
    let loops: Vec<String> = loops_of(places, called)
        .into_iter()
        .take(5)
        .map(|(name, line)| format!("{name} (line {line})"))
        .collect();
    let place = if loops.is_empty() {
        String::new()
    } else {
        format!(", in {}", loops.join(" or "))
    };
    Some(format!(
        "{called} took more than {most} operations in one call: \
         a loop never ends or its work is too much for one tick{place}; \
         do it in parts or in a module, or raise the limit in File › Build Settings"
    ))
}

/// What Rhai calls a data race.
const BUSY: &str = "the function in brackets uses a variable that is being worked on: take the list out first, as in let list = ctx.state.list; list.sort(|a, b| …)";

/// An error's text with its place in the script.
fn error_text(error: &rhai::EvalAltResult) -> String {
    let text = match error {
        rhai::EvalAltResult::ErrorRuntime(value, _) => value.to_string(),
        error => error.to_string(),
    };
    let text = text.replace("Data race detected", BUSY);
    let position = error.position();
    if position.is_none() || text.contains("(line ") {
        text
    } else {
        format!("{text} ({position})")
    }
}

/// Longest name in `ctx.state`, `ctx.fields`, `ctx.globals` and the maps in
/// them, in letters of any alphabet.
pub const MAX_STATE_NAME: usize = 64;

/// Why a value may not be kept between ticks.
enum Unfit {
    /// A name with more letters than `MAX_STATE_NAME`.
    Name(String),
    /// Too much, too deep or of a kind that cannot be kept.
    Value,
}

fn fits(ok: bool) -> std::result::Result<(), Unfit> {
    if ok {
        Ok(())
    } else {
        Err(Unfit::Value)
    }
}

fn named(name: &str) -> std::result::Result<(), Unfit> {
    // Bytes first: they are never fewer than the letters.
    if name.len() > MAX_STATE_NAME && name.chars().count() > MAX_STATE_NAME {
        return Err(Unfit::Name(name.to_string()));
    }
    Ok(())
}

/// Every entry of a map: its name and its value.
fn bounded_map(map: &Map, depth: usize, budget: &mut usize) -> std::result::Result<(), Unfit> {
    for (name, item) in map {
        named(name)?;
        bounded(item, depth, budget)?;
    }
    Ok(())
}

/// Whether a value may be kept between ticks: true/false, numbers, text,
/// vectors, rotations, colours, function pointers, and arrays and maps of
/// those nested up to 8 deep.
fn bounded(value: &Dynamic, depth: usize, budget: &mut usize) -> std::result::Result<(), Unfit> {
    if *budget == 0 {
        return Err(Unfit::Value);
    }
    *budget -= 1;
    // Looked at in place: a copy of a list at every level would cost more
    // than the scripts themselves.
    if let Some(number) = value.read_lock::<FLOAT>() {
        return fits(number.is_finite());
    }
    if let Some(vector) = value.read_lock::<Vec3>() {
        return fits(vector.is_finite());
    }
    if let Some(text) = value.read_lock::<ImmutableString>() {
        return fits(text.len() <= 16 * 1024);
    }
    if let Some(items) = value.read_lock::<Array>() {
        fits(depth < 8)?;
        return items
            .iter()
            .try_for_each(|item| bounded(item, depth + 1, budget));
    }
    if let Some(map) = value.read_lock::<Map>() {
        fits(depth < 8)?;
        return bounded_map(&map, depth + 1, budget);
    }
    fits(
        value.is_unit()
            || value.is::<bool>()
            || value.is::<INT>()
            || value.is::<rhai::FnPtr>()
            || value.is::<Color>()
            || value.is::<crate::buffers::Buffer>()
            || value.is::<crate::dynamic_mesh::MeshRef>()
            || module_value(value)
            || value.is::<crate::nav_build::NavBuild>()
            || value.is::<crate::script_growth::SceneRef>()
            || value.is::<Quat>(),
    )
}

/// A module or a job of one.
#[cfg(feature = "modules")]
fn module_value(value: &Dynamic) -> bool {
    value.is::<crate::modules::ModuleRef>() || value.is::<crate::modules::JobRef>()
}

#[cfg(not(feature = "modules"))]
fn module_value(_: &Dynamic) -> bool {
    false
}

/// A new `ctx.state`, `ctx.fields` or `ctx.globals`.
pub(crate) fn state_map(key: &str, value: Dynamic) -> Outcome<Map> {
    let Some(map) = value.try_cast::<Map>() else {
        return fail(format!("{key} must be a map"));
    };
    check_map(key, &map)?;
    Ok(map)
}

/// How many values one more of them is, `depth` maps and lists deep.
pub(crate) fn weigh(key: &str, value: &Dynamic, depth: usize) -> Outcome<usize> {
    let mut budget = MAX_STATE_VALUES;
    told(key, bounded(value, depth, &mut budget))?;
    Ok(MAX_STATE_VALUES - budget)
}

/// Whether such a map may have an entry of this name.
pub(crate) fn check_name(key: &str, name: &str) -> Outcome<()> {
    told(key, named(name))
}

/// Check a whole map; how many more values it has room for.
pub(crate) fn check_map(key: &str, map: &Map) -> Outcome<usize> {
    let mut budget = MAX_STATE_VALUES;
    let checked =
        fits(map.len() <= MAX_STATE_ENTRIES).and_then(|()| bounded_map(map, 0, &mut budget));
    told(key, checked)?;
    Ok(budget)
}

fn told(key: &str, checked: std::result::Result<(), Unfit>) -> Outcome<()> {
    match checked {
        Ok(()) => Ok(()),
        Err(Unfit::Name(name)) => {
            let letters = name.chars().count();
            let start: String = name.chars().take(MAX_STATE_NAME + 16).collect();
            fail(format!(
                "a name in ctx.{key} has at most {MAX_STATE_NAME} letters, this one has {letters}: \"{start}\""
            ))
        }
        Err(Unfit::Value) => fail(format!(
            "{key} holds at most {MAX_STATE_ENTRIES} entries and {MAX_STATE_VALUES} values: numbers, true/false, text, vec3, color, function pointers, lists of numbers, meshes, modules, and arrays and maps of them up to 8 deep"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn print_and_debug_reach_the_log_with_the_script_path() {
        let cell = Cell::default();
        let sink = lock(&cell).log.clone();
        let engine = engine_with(&cell);
        let Compiled { ast, .. } = compile(
            &engine,
            "fn update(ctx) {\n print(\"hello\");\n debug(42);\n ctx }",
        )
        .unwrap();
        sink.set_current("Scripts/a.rhai".into());
        engine
            .call_fn_with_options::<Map>(
                CallFnOptions::new().eval_ast(false),
                &mut Scope::new(),
                &ast,
                "update",
                (Map::new(),),
            )
            .unwrap();
        let lines = sink.drain();
        assert_eq!(lines.len(), 2);
        assert_eq!(
            (lines[0].path.as_str(), lines[0].text.as_str()),
            ("Scripts/a.rhai", "hello")
        );
        assert_eq!(lines[1].line, Some(3));
        assert!(sink.drain().is_empty());
        // One that talks all the time loses its own lines, and that is told.
        sink.set_current("Scripts/quiet.rhai".into());
        sink.push(None, "here");
        sink.push_as(LogKind::Error, None, "broken");
        sink.set_current("Scripts/loud.rhai".into());
        for at in 0..MAX_LOG_LINES + 10 {
            sink.push(None, &at.to_string());
        }
        sink.push_as(LogKind::Warning, None, "careful");
        let lines = sink.drain();
        assert_eq!(lines.len(), MAX_LOG_LINES + 3);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts[..3], ["here", "broken", "11"]);
        assert!(texts.contains(&"careful") && texts.contains(&"265"));
        let told = lines.last().unwrap();
        assert_eq!(told.path, "Scripts/loud.rhai");
        assert!(told
            .text
            .starts_with("11 lines of this script are not shown"));
        // Not every frame: all of a while together.
        let mut words = Vec::new();
        for _ in 0..DRAINS_PER_WORD {
            for _ in 0..MAX_LOG_LINES + 1 {
                sink.push(None, "x");
            }
            words.extend(
                sink.drain()
                    .into_iter()
                    .filter(|log| log.kind != LogKind::Info),
            );
        }
        assert_eq!(words.len(), 1);
        assert!(words[0].text.starts_with("60 lines"), "{words:?}");
        // Mistakes have a place of their own, but no endless one.
        for _ in 0..MAX_LOG_LINES + 5 {
            sink.push_as(LogKind::Error, None, "again");
        }
        assert_eq!(sink.drain().len(), MAX_LOG_LINES);
        // debug("text") shows the text without quotes; errors carry the line.
        let Compiled { ast, .. } = compile(
            &engine,
            "fn update(ctx) {\n debug(\"s\");\n let b = missing + 1;\n ctx }",
        )
        .unwrap();
        let error = engine
            .call_fn_with_options::<Map>(
                CallFnOptions::new().eval_ast(false),
                &mut Scope::new(),
                &ast,
                "update",
                (Map::new(),),
            )
            .unwrap_err();
        assert_eq!(sink.drain()[0].text, "s");
        assert!(error.to_string().contains("line 3"), "{error}");
    }

    #[test]
    fn checks_hooks_and_rejects_unbounded_execution() {
        assert!(validate_source("fn update(ctx) { ctx }").is_ok());
        // Every lifecycle function is optional, like Unity's messages.
        assert!(validate_source("fn start(ctx) { ctx }").is_ok());
        assert!(validate_source("fn fields() { #{ a: [1] } }").is_err());
        assert!(validate_source("fn update(ctx) { let x = ; }").is_err());
        let engine = engine();
        let Compiled { ast, .. } = compile(engine, "fn update(ctx) { loop { } ctx }").unwrap();
        assert!(engine
            .call_fn_with_options::<Map>(
                CallFnOptions::new().eval_ast(false),
                &mut Scope::new(),
                &ast,
                "update",
                (Map::new(),)
            )
            .is_err());
    }
}
