//! Bounded file-backed Rhai behaviors. No host filesystem, network or process APIs.
use super::Object;
use axiom_animation::RuntimePose;
use axiom_core::{Error, Result};
use axiom_physics::contacts::{ContactConfig, ContactPhase, ContactTracker};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use axiom_scene::Scene;
use glam::{Mat4, Vec2, Vec3};
use rhai::{
    Array, CallFnOptions, Dynamic, Engine, FuncArgs, ImmutableString, Map, Scope, AST, FLOAT, INT,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Most script components in a scene (several may sit on one object).
pub const MAX_SCRIPTS: usize = 256;
/// Most script components on one object.
pub const MAX_SCRIPTS_PER_OBJECT: usize = 32;
pub const MAX_SOURCE_BYTES: usize = 32 * 1024;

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

/// A read-only view of the scene for `ctx.find`, `ctx.find_script` and
/// `ctx.component`: object names and every script's public data, taken at
/// the start of each phase.
#[derive(Clone, Default)]
struct SceneView(Arc<SceneData>);

#[derive(Default)]
struct SceneData {
    names: Vec<(u32, String)>,
    /// (object, script name, #{fields, state, enabled, slot}).
    scripts: Vec<(u32, String, Map)>,
}

/// A message from `ctx.send` / `ctx.broadcast`.
#[derive(Clone)]
struct Message {
    /// None: every script.
    to: Option<u32>,
    function: String,
    value: Dynamic,
}

/// Most messages waiting at once.
pub const MAX_MESSAGES: usize = 256;

/// A script's name: its file name without folders and `.rhai`.
fn script_name(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".rhai").unwrap_or(name)
}

#[derive(Clone)]
struct Positions(Arc<BTreeMap<u32, [f32; 3]>>);

/// Lines kept between two drains; older ones are dropped.
pub const MAX_LOG_LINES: usize = 256;
/// Sound requests kept between two drains; older ones are dropped.
pub const MAX_SOUND_REQUESTS: usize = 64;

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

/// A `print` or `debug` line from a behavior script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptLog {
    pub path: String,
    pub line: Option<u32>,
    pub text: String,
}

/// Collects script output; the script being called is set before each call.
#[derive(Clone, Default)]
struct LogSink {
    current: Arc<std::sync::Mutex<String>>,
    lines: Arc<std::sync::Mutex<std::collections::VecDeque<ScriptLog>>>,
}

impl LogSink {
    fn push(&self, line: Option<u32>, text: &str) {
        let path = self
            .current
            .lock()
            .map(|path| path.clone())
            .unwrap_or_default();
        if let Ok(mut lines) = self.lines.lock() {
            if lines.len() >= MAX_LOG_LINES {
                lines.pop_front();
            }
            lines.push_back(ScriptLog {
                path,
                line,
                text: text.chars().take(1024).collect(),
            });
        }
    }

    fn set_current(&self, path: &str) {
        if let Ok(mut current) = self.current.lock() {
            path.clone_into(&mut current);
        }
    }

    fn drain(&self) -> Vec<ScriptLog> {
        self.lines
            .lock()
            .map(|mut lines| lines.drain(..).collect())
            .unwrap_or_default()
    }
}

fn engine() -> Engine {
    engine_with(None)
}

fn engine_with(sink: Option<LogSink>) -> Engine {
    let mut engine = Engine::new();
    engine
        .set_max_operations(6000)
        .set_max_call_levels(16)
        .set_max_expr_depths(48, 32)
        .set_max_functions(32)
        .set_max_variables(128)
        .set_max_string_size(8192)
        .set_max_array_size(128)
        .set_max_map_size(128)
        .disable_symbol("eval");
    match sink {
        Some(sink) => {
            let debug = sink.clone();
            engine.on_print(move |text| sink.push(None, text)).on_debug(
                move |text, _, position| {
                    // `debug("x")` receives the quoted form; show the text.
                    let text = text
                        .strip_prefix('"')
                        .and_then(|inner| inner.strip_suffix('"'))
                        .unwrap_or(text);
                    debug.push(position.line().map(|line| line as u32), text)
                },
            );
        }
        None => {
            engine.on_print(|_| {}).on_debug(|_, _, _| {});
        }
    }
    engine.register_type_with_name::<Positions>("NodePositions");
    engine.register_type_with_name::<SceneView>("SceneView");
    fn view(ctx: &Map) -> SceneView {
        ctx.get("scene")
            .and_then(|scene| scene.clone().try_cast::<SceneView>())
            .unwrap_or_default()
    }
    // ctx.find("Name"): the first live object with that name, −1 for none.
    engine.register_fn("find", |ctx: &mut Map, name: ImmutableString| -> INT {
        view(ctx)
            .0
            .names
            .iter()
            .find(|(_, known)| known.as_str() == name.as_str())
            .map_or(-1, |(id, _)| *id as INT)
    });
    engine.register_fn(
        "find_all",
        |ctx: &mut Map, name: ImmutableString| -> Array {
            view(ctx)
                .0
                .names
                .iter()
                .filter(|(_, known)| known.as_str() == name.as_str())
                .map(|(id, _)| Dynamic::from(*id as INT))
                .collect()
        },
    );
    // ctx.find_script("GameManager"): the object holding that script (a
    // singleton's home), −1 for none.
    engine.register_fn(
        "find_script",
        |ctx: &mut Map, script: ImmutableString| -> INT {
            view(ctx)
                .0
                .scripts
                .iter()
                .find(|(_, name, _)| name.as_str() == script.as_str())
                .map_or(-1, |(id, _, _)| *id as INT)
        },
    );
    // ctx.component(id, "Health"): that script's #{fields, state,
    // enabled, slot} on the object (like GetComponent), () for none.
    engine.register_fn(
        "component",
        |ctx: &mut Map, id: INT, script: ImmutableString| -> Dynamic {
            view(ctx)
                .0
                .scripts
                .iter()
                .find(|(node, name, _)| *node as INT == id && name.as_str() == script.as_str())
                .map_or(Dynamic::UNIT, |(_, _, data)| Dynamic::from(data.clone()))
        },
    );
    fn post(ctx: &mut Map, to: INT, function: ImmutableString, value: Dynamic) {
        let mut message = Map::new();
        message.insert("to".into(), Dynamic::from(to));
        message.insert("function".into(), Dynamic::from(function));
        message.insert("value".into(), value);
        if let Some(outbox) = ctx.get_mut("outbox") {
            if let Some(mut list) = outbox.write_lock::<Array>() {
                if list.len() < 64 {
                    list.push(Dynamic::from(message));
                }
            }
        }
    }
    // ctx.send(id, "on_hit", value): call on_hit(ctx, value) on the
    // object's scripts in the events phase (like SendMessage).
    engine.register_fn(
        "send",
        |ctx: &mut Map, to: INT, function: ImmutableString, value: Dynamic| {
            post(ctx, to.max(0), function, value)
        },
    );
    engine.register_fn(
        "send",
        |ctx: &mut Map, to: INT, function: ImmutableString| {
            post(ctx, to.max(0), function, Dynamic::UNIT)
        },
    );
    // ctx.broadcast("on_level_start", value): to every script.
    engine.register_fn(
        "broadcast",
        |ctx: &mut Map, function: ImmutableString, value: Dynamic| post(ctx, -1, function, value),
    );
    engine.register_fn("broadcast", |ctx: &mut Map, function: ImmutableString| {
        post(ctx, -1, function, Dynamic::UNIT)
    });
    engine.register_fn("position_of", |nodes: &mut Positions, id: INT| -> Array {
        u32::try_from(id)
            .ok()
            .and_then(|id| nodes.0.get(&id))
            .map(|p| p.iter().copied().map(Dynamic::from).collect())
            .unwrap_or_default()
    });
    crate::script_fields::register(&mut engine);
    engine
}

/// Lifecycle functions a script has (each optional, like Unity's
/// MonoBehaviour messages).
#[derive(Clone, Copy, Default)]
struct Hooks {
    awake: bool,
    on_enable: bool,
    on_disable: bool,
    on_destroy: bool,
    start: bool,
    fixed_update: bool,
    update: bool,
    late_update: bool,
}

/// Lifecycle functions called with (ctx), in the order a tick runs them.
pub const LIFECYCLE: [&str; 8] = [
    "awake",
    "on_enable",
    "start",
    "fixed_update",
    "update",
    "late_update",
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
}

fn argument(argument: &CallArgument) -> Dynamic {
    match argument {
        CallArgument::Event(event) => Dynamic::from(event_map(event)),
        CallArgument::Value(value) => Dynamic::from(*value),
        CallArgument::Text(text) => Dynamic::from(ImmutableString::from(text.as_str())),
        CallArgument::Flag(on) => Dynamic::from(*on),
        CallArgument::Id(id) => Dynamic::from(*id as INT),
        CallArgument::Player(player) => {
            let mut map = Map::new();
            map.insert(
                "index".into(),
                Dynamic::from(player.index.map_or(-1, |index| index as INT)),
            );
            map.insert("id".into(), Dynamic::from(player.node as INT));
            map.insert(
                "device".into(),
                Dynamic::from(ImmutableString::from(player.device_name())),
            );
            Dynamic::from(map)
        }
    }
}

/// This step's script calls, event-system status and players.
#[derive(Clone, Copy, Default)]
pub struct ScriptEvents<'a> {
    pub calls: &'a [ScriptCall],
    pub status: EventStatus,
    pub players: Option<&'a crate::players::PlayerRuntime>,
    /// The canvases' layout (`ctx.rect`, `ctx.screen`).
    pub ui: Option<&'a crate::ui::UiLayout>,
    /// NavMesh Agents (`ctx.destination` and the agent's state).
    pub navigation: Option<&'a crate::navigation::NavRuntime>,
    /// Character Controllers and Wheel Colliders (`ctx.is_grounded`,
    /// `ctx.rpm`…).
    pub physics: Option<&'a crate::physics_runtime::PhysicsRuntime>,
    /// Video Players, Playable Directors and UI Documents
    /// (`ctx.video_time`, `ctx.timeline_time`, `ctx.ui_text`…).
    pub media: Option<&'a crate::media::MediaRuntime>,
    /// UI controls and Text objects (`ctx.text`, `ctx.value`).
    pub widgets: Option<(
        &'a crate::ui::UiComponents,
        &'a crate::ui_widgets::WidgetRuntime,
    )>,
}

/// Where a script sends its NavMesh Agent (`ctx.destination`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Destination {
    Point(glam::Vec3),
    /// An object's current position.
    Object(u32),
    Stop,
}

/// An action state as script maps: values, presses and releases. Without
/// a state (a player waiting to join) every action of `names` reads zero.
fn action_maps(
    state: Option<&axiom_input::InputState>,
    names: &axiom_input::InputState,
) -> (Map, Map, Map) {
    let (mut values, mut pressed, mut released) = (Map::new(), Map::new(), Map::new());
    for (name, value) in names.iter() {
        let value = state
            .and_then(|state| state.action(name).ok())
            .unwrap_or_else(|| {
                let _ = value;
                axiom_input::ActionValue::default()
            });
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

fn event_map(event: &crate::events::EventData) -> Map {
    let mut map = Map::new();
    let id = |node: Option<u32>| Dynamic::from(node.map_or(-1, |node| node as INT));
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
            Dynamic::from(point.iter().copied().map(Dynamic::from).collect::<Array>())
        }),
    );
    map.insert("other".into(), id(event.other));
    map.insert("move_x".into(), Dynamic::from(event.direction[0] as INT));
    map.insert("move_y".into(), Dynamic::from(event.direction[1] as INT));
    map
}

/// Two-parameter functions of a script (event handlers).
fn handlers(ast: &AST) -> std::collections::BTreeSet<String> {
    ast.iter_functions()
        .filter(|function| function.params.len() == 2)
        .map(|function| function.name.to_string())
        .take(256)
        .collect()
}

struct Compiled {
    ast: AST,
    hooks: Hooks,
    fields: Vec<crate::script_fields::FieldSpec>,
    order: i32,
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
        .compile(source)
        .map_err(|error| Error(error.to_string()))?;
    let mut ast = AST::empty();
    for (path, library) in libraries {
        if library.len() > MAX_SOURCE_BYTES {
            return Err(Error(format!("{path}: script exceeds source byte limit")));
        }
        let mut compiled = engine
            .compile(library)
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
    };
    // Top-level statements never run (no side effects at load).
    ast.clear_statements();
    let (fields, order) = crate::script_fields::read_info(engine, &own, source)?;
    Ok(Compiled {
        ast,
        hooks,
        fields,
        order,
    })
}

/// What a script declares (public fields, execution order) and which
/// lifecycle functions and handlers it has; fails like loading would.
pub fn script_info(source: &str) -> Result<crate::script_fields::ScriptInfo> {
    let compiled = compile(&engine(), source)?;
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

/// `ctx.destination` as a request: `[x, y, z]`, an object id or `()`.
fn destination_request(value: &Dynamic) -> Option<Destination> {
    if value.is_unit() {
        return Some(Destination::Stop);
    }
    if let Some(id) = value.clone().try_cast::<INT>() {
        return u32::try_from(id).ok().map(Destination::Object);
    }
    let array = value.clone().try_cast::<Array>()?;
    if array.len() != 3 {
        return None;
    }
    let mut point = [0.0_f32; 3];
    for (slot, item) in point.iter_mut().zip(array) {
        let number = item
            .clone()
            .try_cast::<FLOAT>()
            .or_else(|| item.try_cast::<INT>().map(|v| v as FLOAT))?;
        if !number.is_finite() || number.abs() > 100_000.0 {
            return None;
        }
        *slot = number;
    }
    Some(Destination::Point(glam::Vec3::from_array(point)))
}

pub fn validate_source(source: &str) -> Result<()> {
    compile(&engine(), source).map(|_| ())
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

pub(crate) struct Instance {
    pub(crate) node: u32,
    pub(crate) slot: usize,
    path: String,
    ast: AST,
    hooks: Hooks,
    /// Functions taking (ctx, event).
    handlers: std::collections::BTreeSet<String>,
    /// Execution order (lower first).
    order: i32,
    authored_enabled: bool,
    pub(crate) enabled: bool,
    /// Lifecycle progress: `awake`, `on_enable` (active) and `start` done.
    awake: bool,
    active: bool,
    started: bool,
    destroyed: bool,
    authored_fields: Map,
    pub(crate) fields: Map,
    pub(crate) state: Map,
}

/// Where a scripted object is: scripts of one object share it.
#[derive(Clone, Copy)]
struct Pose {
    authored: Mat4,
    pose: Mat4,
    yaw: f32,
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
    Update,
    Late,
}

const PHASES: [Phase; 8] = [
    Phase::Awake,
    Phase::Enable,
    Phase::Start,
    Phase::Contacts,
    Phase::Fixed,
    Phase::Handlers,
    Phase::Update,
    Phase::Late,
];

/// Contacts of one object this tick: other object ids, and whether the
/// pair involves a trigger.
#[derive(Default, Clone)]
struct ObjectContacts {
    touching: Array,
    entered: Vec<(INT, bool)>,
    stayed: Vec<(INT, bool)>,
    exited: Vec<(INT, bool)>,
}

/// Everything a tick's script runs share.
struct StepEnv<'a, 'w> {
    world: &'w mut World,
    objects: &'a [Object],
    input: Vec2,
    actions: Option<&'a axiom_input::InputState>,
    events: ScriptEvents<'a>,
    values: Map,
    pressed: Map,
    released: Map,
    positions: Positions,
    tick: u64,
    contacts: BTreeMap<u32, ObjectContacts>,
}

pub(crate) struct Behaviors {
    engine: Engine,
    pub(crate) instances: Vec<Instance>,
    poses: BTreeMap<u32, Pose>,
    /// Objects destroyed this phase (`ctx.destroy`), despawned after their
    /// scripts' `on_disable` and `on_destroy`.
    destroying: Vec<u32>,
    /// Object names (`ctx.find`).
    names: BTreeMap<u32, String>,
    /// The scene as scripts see it during the current phase.
    view: SceneView,
    /// Messages waiting for the next events phase, and those being
    /// delivered in it.
    messages: Vec<Message>,
    delivering: Vec<Message>,
    shared: Map,
    log: LogSink,
    sounds: std::sync::Mutex<std::collections::VecDeque<SoundRequest>>,
    particles: std::sync::Mutex<std::collections::VecDeque<ParticleRequest>>,
    animations: std::sync::Mutex<std::collections::VecDeque<crate::animators::AnimationRequest>>,
    /// Touching pairs (triggers included) observed for `ctx.touching`,
    /// `ctx.entered` / `ctx.exited` and `on_enter` / `on_exit`.
    contacts: ContactTracker,
    /// Input tick seen by the previous fixed step and each action's
    /// active state then.
    input_tick: Option<u64>,
    input_active: Vec<bool>,
    /// `ctx.select` of the last step: select an object or nothing.
    select_request: Option<Option<u32>>,
    /// `ctx.join_player` devices of the last step.
    join_requests: Vec<usize>,
    /// `ctx.destination` changes of the last step, by agent object.
    destinations: Vec<(u32, Destination)>,
    /// `ctx.move`, `ctx.add_force`, wheel inputs… of the last step.
    physics: Vec<(u32, crate::physics_runtime::PhysicsRequest)>,
    /// Video and timeline requests of this step.
    media: Vec<(u32, crate::media::MediaRequest)>,
    /// UI Text and control changes of this step.
    widget_edits: Vec<(u32, Option<String>, Option<crate::ui_widgets::WidgetValue>)>,
    /// UI Document changes of this step.
    documents: Vec<(u32, crate::media::DocumentEdit)>,
}

/// Most touching pairs tracked for scripts.
pub const MAX_SCRIPT_CONTACTS: usize = 4096;

impl Behaviors {
    /// `extras`: hidden nodes holding further components of objects.
    pub(crate) fn new(
        scene: &Scene,
        sources: &[ScriptSource],
        extras: &BTreeMap<u32, u32>,
    ) -> Result<Self> {
        if sources.len() > MAX_SCRIPTS {
            return Err(Error("too many script components".into()));
        }
        let log = LogSink::default();
        let engine = engine_with(Some(log.clone()));
        let mut instances: Vec<Instance> = Vec::new();
        let mut poses = BTreeMap::new();
        for source in sources {
            if instances
                .iter()
                .any(|instance| instance.node == source.node && instance.slot == source.slot)
            {
                return Err(Error("two scripts in one slot".into()));
            }
            if instances
                .iter()
                .filter(|instance| instance.node == source.node)
                .count()
                >= MAX_SCRIPTS_PER_OBJECT
            {
                return Err(Error(format!(
                    "at most {MAX_SCRIPTS_PER_OBJECT} scripts on one object"
                )));
            }
            let authored = scene.world_matrix(source.node)?;
            poses.entry(source.node).or_insert(Pose {
                authored,
                pose: authored,
                yaw: 0.0,
            });
            let compiled = compile_with(&engine, &source.source, &source.libraries)
                .map_err(|error| Error(format!("{}: {error}", source.path)))?;
            let fields =
                crate::script_fields::field_map(&compiled.fields, &source.fields, &source.data);
            instances.push(Instance {
                node: source.node,
                slot: source.slot,
                path: source.path.clone(),
                handlers: handlers(&compiled.ast),
                ast: compiled.ast,
                hooks: compiled.hooks,
                order: compiled.order,
                authored_enabled: !source.disabled,
                enabled: !source.disabled,
                awake: false,
                active: false,
                started: false,
                destroyed: false,
                authored_fields: fields.clone(),
                fields,
                state: Map::new(),
            });
        }
        // Execution order, then hierarchy id and component order.
        instances.sort_by_key(|instance| (instance.order, instance.node, instance.slot));
        Ok(Self {
            engine,
            instances,
            poses,
            destroying: Vec::new(),
            names: scene
                .document()
                .nodes
                .iter()
                .filter(|node| !extras.contains_key(&node.id))
                .map(|node| (node.id, node.name.clone()))
                .collect(),
            view: SceneView::default(),
            messages: Vec::new(),
            delivering: Vec::new(),
            shared: Map::new(),
            log,
            sounds: Default::default(),
            particles: Default::default(),
            animations: Default::default(),
            contacts: ContactTracker::new(ContactConfig {
                max_pairs: MAX_SCRIPT_CONTACTS,
                include_nonresponding: true,
                tolerance: 0.01,
                ..ContactConfig::default()
            })?,
            input_tick: None,
            input_active: Vec::new(),
            select_request: None,
            join_requests: Vec::new(),
            destinations: Vec::new(),
            physics: Vec::new(),
            media: Vec::new(),
            documents: Vec::new(),
            widget_edits: Vec::new(),
        })
    }

    /// Devices scripts asked to join with `ctx.join_player`.
    pub(crate) fn take_joins(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.join_requests)
    }

    /// Whether a script on `node` has `function(ctx, event)`.
    pub(crate) fn has_handler(&self, node: u32, function: &str) -> bool {
        self.instances
            .iter()
            .any(|instance| instance.node == node && instance.handlers.contains(function))
    }

    /// Physics requests of the last step (Character Controller moves,
    /// forces, wheel inputs).
    pub(crate) fn take_media(&mut self) -> Vec<(u32, crate::media::MediaRequest)> {
        std::mem::take(&mut self.media)
    }

    #[allow(clippy::type_complexity)]
    pub(crate) fn take_widget_edits(
        &mut self,
    ) -> Vec<(u32, Option<String>, Option<crate::ui_widgets::WidgetValue>)> {
        std::mem::take(&mut self.widget_edits)
    }

    pub(crate) fn take_documents(&mut self) -> Vec<(u32, crate::media::DocumentEdit)> {
        std::mem::take(&mut self.documents)
    }

    pub(crate) fn take_physics(&mut self) -> Vec<(u32, crate::physics_runtime::PhysicsRequest)> {
        std::mem::take(&mut self.physics)
    }

    /// Destinations scripts gave their agents in the last step.
    pub(crate) fn take_destinations(&mut self) -> Vec<(u32, Destination)> {
        std::mem::take(&mut self.destinations)
    }

    /// Place the script's object where something else (a NavMesh Agent)
    /// moved it, so `ctx.x`, `ctx.y`, `ctx.z` and `ctx.yaw` read it.
    pub(crate) fn sync_pose(&mut self, node: u32, matrix: Mat4) {
        if let Some(pose) = self.poses.get_mut(&node) {
            pose.pose = matrix;
            let forward = matrix.z_axis.truncate();
            if forward.x.abs() + forward.z.abs() > 1e-6 {
                pose.yaw = forward.x.atan2(forward.z).to_degrees().rem_euclid(360.0);
            }
        }
    }

    /// A selection asked for with `ctx.select` in the last step.
    pub(crate) fn take_select(&mut self) -> Option<Option<u32>> {
        self.select_request.take()
    }

    /// Script output since the last call.
    pub(crate) fn drain_logs(&self) -> Vec<ScriptLog> {
        self.log.drain()
    }

    /// Particle requests since the last call, in order.
    pub(crate) fn drain_particles(&self) -> Vec<ParticleRequest> {
        self.particles
            .lock()
            .map(|mut requests| requests.drain(..).collect())
            .unwrap_or_default()
    }

    /// Animator requests since the last call, in order.
    pub(crate) fn drain_animations(&self) -> Vec<crate::animators::AnimationRequest> {
        self.animations
            .lock()
            .map(|mut requests| requests.drain(..).collect())
            .unwrap_or_default()
    }

    /// Sound requests since the last call, in order.
    pub(crate) fn drain_sounds(&self) -> Vec<SoundRequest> {
        self.sounds
            .lock()
            .map(|mut sounds| sounds.drain(..).collect())
            .unwrap_or_default()
    }
}

fn request_sound(
    sounds: &std::sync::Mutex<std::collections::VecDeque<SoundRequest>>,
    node: u32,
    play: bool,
) {
    if let Ok(mut sounds) = sounds.lock() {
        if sounds.len() >= MAX_SOUND_REQUESTS {
            sounds.pop_front();
        }
        sounds.push_back(SoundRequest { node, play });
    }
}

impl Behaviors {
    pub(crate) fn matrix(&self, node: u32) -> Option<Mat4> {
        self.poses.get(&node).map(|pose| pose.pose)
    }

    pub(crate) fn status(&self) -> Option<String> {
        self.shared
            .get("status")?
            .clone()
            .try_cast::<ImmutableString>()
            .map(|value| value.to_string())
    }

    pub(crate) fn reset(&mut self) {
        self.shared.clear();
        self.contacts.clear();
        self.input_tick = None;
        self.input_active.clear();
        if let Ok(mut requests) = self.particles.lock() {
            requests.clear();
        }
        if let Ok(mut requests) = self.animations.lock() {
            requests.clear();
        }
        if let Ok(mut sounds) = self.sounds.lock() {
            sounds.clear();
        }
        self.destroying.clear();
        self.messages.clear();
        self.delivering.clear();
        for pose in self.poses.values_mut() {
            pose.pose = pose.authored;
            pose.yaw = 0.0;
        }
        for instance in &mut self.instances {
            instance.awake = false;
            instance.active = false;
            instance.started = false;
            instance.destroyed = false;
            instance.enabled = instance.authored_enabled;
            instance.fields = instance.authored_fields.clone();
            instance.state.clear();
        }
    }

    pub(crate) fn step(
        &mut self,
        world: &mut World,
        objects: &[Object],
        animation: Option<&RuntimePose>,
        input: Vec2,
        actions: Option<&axiom_input::InputState>,
        events: ScriptEvents<'_>,
    ) -> Result<()> {
        self.destinations.clear();
        // Action values and this tick's press/release edges, shared by
        // every script.
        // A frame samples input once but may run zero or several fixed
        // ticks: edges come from the sample on its first tick and from
        // active-state changes since the previous tick, so a press is seen
        // exactly once.
        let (mut values, mut pressed, mut released) = (Map::new(), Map::new(), Map::new());
        if let Some(actions) = actions {
            let fresh = self.input_tick != Some(actions.tick());
            self.input_tick = Some(actions.tick());
            self.input_active.resize(actions.map().actions.len(), false);
            for ((name, value), was) in actions.iter().zip(&mut self.input_active) {
                let down = (fresh && value.pressed) || (value.active && !*was);
                let up = (fresh && value.released) || (!value.active && *was);
                *was = value.active;
                values.insert(name.into(), Dynamic::from(value.value));
                pressed.insert(name.into(), Dynamic::from(down));
                released.insert(name.into(), Dynamic::from(up));
            }
        }
        let positions = {
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
            let positions = objects
                .iter()
                .filter(|object| object.extra_of.is_none())
                .filter_map(|object| {
                    world.get(object.entity).ok()?;
                    let position = bodies.get(object.entity).map_or_else(
                        || {
                            self.matrix(object.node)
                                .or_else(|| {
                                    animation.and_then(|pose| pose.world_matrix(object.node))
                                })
                                .unwrap_or(object.matrix)
                                .w_axis
                                .truncate()
                                .to_array()
                        },
                        |body| body.position,
                    );
                    Some((object.node, position))
                })
                .collect();
            Positions(Arc::new(positions))
        };
        let tick = world.tick();
        if self.contacts.tick().is_some_and(|previous| tick < previous) {
            self.contacts.clear();
        }
        self.contacts.sample(world)?;
        // This tick's contacts by object entity.
        let mut contacts: BTreeMap<u32, ObjectContacts> = BTreeMap::new();
        {
            let bodies = world.components().column::<Body3d>(BODY_COMPONENT)?;
            let node_of = |entity: u32| {
                objects
                    .iter()
                    .find(|object| object.entity == entity)
                    .map(|object| object.extra_of.unwrap_or(object.node) as INT)
            };
            // A further collider's contacts belong to its object.
            let entity_of = |entity: u32| {
                objects
                    .iter()
                    .find(|object| object.entity == entity)
                    .and_then(|object| object.extra_of)
                    .and_then(|owner| objects.iter().find(|object| object.node == owner))
                    .map_or(entity, |object| object.entity)
            };
            for event in self.contacts.events() {
                let (a, b) = (event.pair.a, event.pair.b);
                let trigger = [a, b]
                    .iter()
                    .any(|entity| bodies.get(*entity).is_some_and(|body| body.trigger));
                for (own, other) in [(a, b), (b, a)] {
                    let Some(other) = node_of(other) else {
                        continue;
                    };
                    let lists = contacts.entry(entity_of(own)).or_default();
                    match event.phase {
                        ContactPhase::Begin => {
                            lists.entered.push((other, trigger));
                            lists.touching.push(Dynamic::from(other));
                        }
                        ContactPhase::Stay => {
                            lists.stayed.push((other, trigger));
                            lists.touching.push(Dynamic::from(other));
                        }
                        ContactPhase::End => lists.exited.push((other, trigger)),
                    }
                }
            }
        }
        let mut env = StepEnv {
            world,
            objects,
            input,
            actions,
            events,
            values,
            pressed,
            released,
            positions,
            tick,
            contacts,
        };
        // Each phase runs for every script, in execution order, before the
        // next one starts.
        for phase in PHASES {
            self.view = self.scene_view(&env);
            if phase == Phase::Handlers {
                self.delivering = std::mem::take(&mut self.messages);
            }
            for index in 0..self.instances.len() {
                let node = self.instances[index].node;
                let alive = env
                    .objects
                    .iter()
                    .find(|object| object.node == node)
                    .is_some_and(|object| env.world.get(object.entity).is_ok());
                if !alive {
                    continue;
                }
                let calls = self.phase_calls(index, phase, &env);
                if !calls.is_empty() {
                    self.run(index, &calls, &mut env)?;
                }
            }
            self.finish_destroyed(&mut env)?;
            self.delivering.clear();
        }
        Ok(())
    }

    /// Live objects' names and every script's public data.
    fn scene_view(&self, env: &StepEnv<'_, '_>) -> SceneView {
        let alive = |node: u32| {
            env.objects
                .iter()
                .find(|object| object.node == node)
                .is_some_and(|object| env.world.get(object.entity).is_ok())
        };
        let names = self
            .names
            .iter()
            .filter(|(node, _)| alive(**node))
            .map(|(node, name)| (*node, name.clone()))
            .collect();
        let mut scripts: Vec<(u32, usize, String, Map)> = self
            .instances
            .iter()
            .filter(|instance| !instance.destroyed && alive(instance.node))
            .map(|instance| {
                let mut data = Map::new();
                data.insert("fields".into(), Dynamic::from(instance.fields.clone()));
                data.insert("state".into(), Dynamic::from(instance.state.clone()));
                data.insert("enabled".into(), Dynamic::from(instance.enabled));
                data.insert("slot".into(), Dynamic::from(instance.slot as INT));
                (
                    instance.node,
                    instance.slot,
                    script_name(&instance.path).to_owned(),
                    data,
                )
            })
            .collect();
        scripts.sort_by_key(|(node, slot, _, _)| (*node, *slot));
        let scripts = scripts
            .into_iter()
            .map(|(node, _, name, data)| (node, name, data))
            .collect();
        SceneView(Arc::new(SceneData { names, scripts }))
    }

    /// The functions `phase` calls on script `index`, updating its
    /// lifecycle progress.
    fn phase_calls(
        &mut self,
        index: usize,
        phase: Phase,
        env: &StepEnv<'_, '_>,
    ) -> Vec<(String, Option<Dynamic>)> {
        let instance = &mut self.instances[index];
        let mut calls = Vec::new();
        if instance.destroyed {
            return calls;
        }
        let hooks = instance.hooks;
        let running = instance.enabled && instance.active;
        let mut call = |wanted: bool, name: &str| {
            if wanted {
                calls.push((name.to_owned(), None));
            }
        };
        match phase {
            Phase::Awake => {
                if !instance.awake {
                    instance.awake = true;
                    call(hooks.awake, "awake");
                }
            }
            Phase::Enable => {
                if instance.enabled && !instance.active {
                    instance.active = true;
                    call(hooks.on_enable, "on_enable");
                } else if !instance.enabled && instance.active {
                    instance.active = false;
                    call(hooks.on_disable, "on_disable");
                }
            }
            Phase::Start => {
                if running && !instance.started {
                    instance.started = true;
                    call(hooks.start, "start");
                }
            }
            Phase::Fixed => call(running && hooks.fixed_update, "fixed_update"),
            Phase::Update => call(running && hooks.update, "update"),
            Phase::Late => call(running && hooks.late_update, "late_update"),
            Phase::Contacts if running => {
                let entity = env
                    .objects
                    .iter()
                    .find(|object| object.node == instance.node)
                    .map(|object| object.entity);
                if let Some(lists) = entity.and_then(|entity| env.contacts.get(&entity)) {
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
                                if instance.handlers.contains(name) {
                                    calls.push((name.to_owned(), Some(Dynamic::from(other))));
                                }
                            }
                        }
                    }
                }
            }
            Phase::Handlers if running => {
                for message in &self.delivering {
                    if message.to.is_none_or(|to| to == instance.node)
                        && instance.handlers.contains(&message.function)
                    {
                        calls.push((message.function.clone(), Some(message.value.clone())));
                    }
                }
                for event in env
                    .events
                    .calls
                    .iter()
                    .filter(|event| event.node == instance.node)
                {
                    if instance.handlers.contains(&event.function) {
                        calls.push((event.function.clone(), Some(argument(&event.argument))));
                    }
                }
            }
            Phase::Contacts | Phase::Handlers => {}
        }
        calls
    }

    /// Objects destroyed by scripts: their scripts get `on_disable` and
    /// `on_destroy`, then the objects leave the world.
    fn finish_destroyed(&mut self, env: &mut StepEnv<'_, '_>) -> Result<()> {
        for _ in 0..64 {
            let nodes = std::mem::take(&mut self.destroying);
            if nodes.is_empty() {
                return Ok(());
            }
            for node in nodes {
                for index in 0..self.instances.len() {
                    let instance = &mut self.instances[index];
                    if instance.node != node || instance.destroyed {
                        continue;
                    }
                    instance.destroyed = true;
                    let mut calls = Vec::new();
                    if instance.active && instance.hooks.on_disable {
                        calls.push(("on_disable".to_owned(), None));
                    }
                    if instance.awake && instance.hooks.on_destroy {
                        calls.push(("on_destroy".to_owned(), None));
                    }
                    instance.active = false;
                    if !calls.is_empty() {
                        self.run(index, &calls, env)?;
                    }
                }
                if let Some(object) = env.objects.iter().find(|object| object.node == node) {
                    if env.world.get(object.entity).is_ok() {
                        env.world.despawn(object.entity)?;
                        super::despawn_extras(env.world, env.objects, node)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Run `calls` on script `index` with one ctx: build it from the
    /// object's state, call each function in turn (each returns ctx), then
    /// apply what the script changed.
    fn run(
        &mut self,
        index: usize,
        calls: &[(String, Option<Dynamic>)],
        env: &mut StepEnv<'_, '_>,
    ) -> Result<()> {
        let StepEnv {
            world,
            objects,
            input,
            actions,
            events,
            values,
            pressed,
            released,
            positions,
            tick,
            contacts,
        } = env;
        let (input, actions, tick) = (*input, *actions, *tick);
        let ScriptEvents {
            players,
            ui,
            navigation,
            physics,
            media,
            widgets,
            status,
            ..
        } = *events;
        let world: &mut World = world;
        let objects: &[Object] = objects;
        let instance = &mut self.instances[index];
        let pose = self
            .poses
            .get(&instance.node)
            .copied()
            .ok_or_else(|| Error("missing scripted object pose".into()))?;
        self.log.set_current(&instance.path);
        let Some(object) = objects.iter().find(|object| object.node == instance.node) else {
            return Err(Error("missing scripted object".into()));
        };
        if world.get(object.entity).is_err() {
            return Ok(());
        }
        let body = world
            .components()
            .column::<Body3d>(BODY_COMPONENT)?
            .get(object.entity)
            .cloned();
        let position = body
            .as_ref()
            .map_or(pose.pose.w_axis.truncate().to_array(), |body| body.position);
        let velocity = body.as_ref().map_or([0.0; 3], |body| body.velocity);
        let lists = contacts.get(&object.entity).cloned().unwrap_or_default();
        let touching = lists.touching;
        let ids = |list: &[(INT, bool)]| -> Array {
            list.iter()
                .map(|(other, _)| Dynamic::from(*other))
                .collect()
        };
        let (entered, exited) = (ids(&lists.entered), ids(&lists.exited));
        let mut ctx = Map::new();
        for (name, value) in [
            ("x", position[0]),
            ("y", position[1]),
            ("z", position[2]),
            ("vx", velocity[0]),
            ("vy", velocity[1]),
            ("vz", velocity[2]),
            ("yaw", pose.yaw),
            ("dt", super::FIXED_DT as f32),
            ("time", tick as f32 * super::FIXED_DT as f32),
            ("input_x", input.x),
            ("input_z", input.y),
        ] {
            ctx.insert(name.into(), Dynamic::from(value));
        }
        ctx.insert("id".into(), Dynamic::from(instance.node as INT));
        ctx.insert("has_body".into(), Dynamic::from(body.is_some()));
        ctx.insert(
            "dynamic".into(),
            Dynamic::from(body.as_ref().is_some_and(|body| body.inverse_mass > 0.0)),
        );
        ctx.insert("destroy".into(), Dynamic::from(false));
        ctx.insert("play_sound".into(), Dynamic::from(false));
        ctx.insert("stop_sound".into(), Dynamic::from(false));
        ctx.insert("play_particles".into(), Dynamic::from(false));
        ctx.insert("stop_particles".into(), Dynamic::from(false));
        ctx.insert("emit_particles".into(), Dynamic::from(0 as INT));
        ctx.insert(
            "play_animation".into(),
            Dynamic::from(ImmutableString::new()),
        );
        ctx.insert("stop_animation".into(), Dynamic::from(false));
        ctx.insert("nodes".into(), Dynamic::from(positions.clone()));
        ctx.insert("state".into(), Dynamic::from(instance.state.clone()));
        ctx.insert("fields".into(), Dynamic::from(instance.fields.clone()));
        ctx.insert("scene".into(), Dynamic::from(self.view.clone()));
        ctx.insert("outbox".into(), Dynamic::from(Array::new()));
        ctx.insert(
            "name".into(),
            Dynamic::from(ImmutableString::from(
                self.names.get(&instance.node).map_or("", String::as_str),
            )),
        );
        ctx.insert("enabled".into(), Dynamic::from(instance.enabled));
        ctx.insert("slot".into(), Dynamic::from(instance.slot as INT));
        ctx.insert("globals".into(), Dynamic::from(self.shared.clone()));
        ctx.insert("touching".into(), Dynamic::from(touching));
        // A Player Input object reads its own device.
        let player = players.and_then(|players| players.player(instance.node));
        if let (Some(players), Some(actions)) = (players.filter(|_| player.is_some()), actions) {
            let state = players.input_for(instance.node, actions).flatten();
            let (own_values, own_pressed, own_released) = action_maps(state, actions);
            ctx.insert("input".into(), Dynamic::from(own_values));
            ctx.insert("pressed".into(), Dynamic::from(own_pressed));
            ctx.insert("released".into(), Dynamic::from(own_released));
        } else {
            ctx.insert("input".into(), Dynamic::from(values.clone()));
            ctx.insert("pressed".into(), Dynamic::from(pressed.clone()));
            ctx.insert("released".into(), Dynamic::from(released.clone()));
        }
        ctx.insert(
            "player".into(),
            Dynamic::from(
                player
                    .and_then(|player| player.index)
                    .map_or(-1, |index| index as INT),
            ),
        );
        ctx.insert(
            "joined".into(),
            Dynamic::from(player.is_some_and(|player| player.joined())),
        );
        ctx.insert(
            "device".into(),
            Dynamic::from(ImmutableString::from(
                player
                    .map(|player| player.device_name())
                    .unwrap_or_default(),
            )),
        );
        ctx.insert("join_player".into(), Dynamic::from(-1 as INT));
        if let Some(ui) = ui {
            let array = |values: &[f32]| {
                Dynamic::from(values.iter().map(|v| Dynamic::from(*v)).collect::<Array>())
            };
            ctx.insert("screen".into(), array(&ui.screen));
            if let Some(rect) = ui.rects.get(&instance.node) {
                // Screen pixels for screen-space canvases, canvas units
                // (lower left, size) for world-space ones.
                let bounds = rect.screen_bounds().unwrap_or_else(|| {
                    let [x, y] = rect.corners[0];
                    [x, y, rect.size[0], rect.size[1]]
                });
                ctx.insert("rect".into(), array(&bounds));
            }
        }
        // The agent on this object: where it goes and how far it is.
        let agent = navigation.and_then(|navigation| navigation.status(instance.node));
        let destination_in = agent.map(|status| match status.destination {
            Some(point) => Dynamic::from(
                point
                    .to_array()
                    .iter()
                    .map(|v| Dynamic::from(*v as FLOAT))
                    .collect::<Array>(),
            ),
            None => Dynamic::UNIT,
        });
        if let (Some(status), Some(destination)) = (agent, &destination_in) {
            ctx.insert("destination".into(), destination.clone());
            ctx.insert(
                "remaining_distance".into(),
                Dynamic::from(status.remaining_distance as FLOAT),
            );
            ctx.insert("has_path".into(), Dynamic::from(status.has_path));
            ctx.insert("on_link".into(), Dynamic::from(status.on_link));
            ctx.insert("on_navmesh".into(), Dynamic::from(status.on_navmesh));
            ctx.insert(
                "agent_speed".into(),
                Dynamic::from(status.velocity.length() as FLOAT),
            );
        }
        for key in ["move", "simple_move", "add_force", "add_torque"] {
            ctx.insert(key.into(), Dynamic::UNIT);
        }
        let physics_in = physics.and_then(|physics| physics.status(instance.node));
        if let Some(status) = physics_in {
            if status.controller {
                ctx.insert("is_grounded".into(), Dynamic::from(status.grounded));
                ctx.insert(
                    "controller_velocity".into(),
                    Dynamic::from(
                        status
                            .velocity
                            .to_array()
                            .iter()
                            .map(|v| Dynamic::from(*v as FLOAT))
                            .collect::<Array>(),
                    ),
                );
            }
            if status.wheel {
                ctx.insert("rpm".into(), Dynamic::from(status.rpm as FLOAT));
                ctx.insert(
                    "wheel_grounded".into(),
                    Dynamic::from(status.wheel_grounded),
                );
            }
            ctx.insert(
                "motor_torque".into(),
                Dynamic::from(status.motor_torque as FLOAT),
            );
            ctx.insert(
                "brake_torque".into(),
                Dynamic::from(status.brake_torque as FLOAT),
            );
            ctx.insert(
                "steer_angle".into(),
                Dynamic::from(status.steer_angle as FLOAT),
            );
        }
        let video_in = media.and_then(|media| media.video(instance.node));
        let director_in = media.and_then(|media| media.director(instance.node));
        let document_in = media.is_some_and(|media| media.document(instance.node).is_some());
        for (clock, prefix) in [(video_in, "video"), (director_in, "timeline")] {
            if let Some(clock) = clock {
                ctx.insert(
                    format!("{prefix}_time").into(),
                    Dynamic::from(clock.time as FLOAT),
                );
                ctx.insert(
                    format!("{prefix}_length").into(),
                    Dynamic::from(clock.length as FLOAT),
                );
                ctx.insert(
                    format!("{prefix}_playing").into(),
                    Dynamic::from(clock.playing),
                );
                for action in ["play", "pause", "stop"] {
                    ctx.insert(format!("{action}_{prefix}").into(), Dynamic::from(false));
                }
            }
        }
        // UI: a Text's text and a control's value, writable.
        let text_in = widgets
            .filter(|(ui, _)| ui.texts.contains_key(&instance.node))
            .and_then(|(ui, runtime)| runtime.text_of(ui, instance.node));
        if let Some(text) = &text_in {
            ctx.insert(
                "text".into(),
                Dynamic::from(ImmutableString::from(text.as_str())),
            );
        }
        let value_in = widgets.and_then(|(ui, runtime)| runtime.value(ui, instance.node));
        if let Some(value) = &value_in {
            use crate::ui_widgets::WidgetValue;
            let dynamic = match value {
                WidgetValue::Flag(on) => Dynamic::from(*on),
                WidgetValue::Number(number) => Dynamic::from(*number as FLOAT),
                WidgetValue::Text(text) => Dynamic::from(ImmutableString::from(text.as_str())),
                WidgetValue::None => Dynamic::UNIT,
            };
            ctx.insert("value".into(), dynamic);
        }
        if document_in {
            ctx.insert("ui_text".into(), Dynamic::from(Map::new()));
            ctx.insert("ui_show".into(), Dynamic::from(Map::new()));
            ctx.insert("ui_value".into(), Dynamic::from(Map::new()));
        }
        ctx.insert("entered".into(), Dynamic::from(entered.clone()));
        ctx.insert("exited".into(), Dynamic::from(exited.clone()));
        let id = |node: Option<u32>| Dynamic::from(node.map_or(-1, |node| node as INT));
        ctx.insert("hovered".into(), id(status.hovered));
        ctx.insert("selected".into(), id(status.selected));
        ctx.insert("select".into(), Dynamic::from(-2 as INT));
        for (name, argument) in calls {
            ctx = match argument {
                None => call(&self.engine, instance, name, (ctx,))?,
                Some(argument) => call(&self.engine, instance, name, (ctx, argument.clone()))?,
            };
        }
        let next_position = [number(&ctx, "x")?, number(&ctx, "y")?, number(&ctx, "z")?];
        let next_velocity = [
            number(&ctx, "vx")?,
            number(&ctx, "vy")?,
            number(&ctx, "vz")?,
        ];
        let yaw = number(&ctx, "yaw")?.rem_euclid(360.0);
        let state = state_map(&ctx, "state")?;
        let fields = state_map(&ctx, "fields")?;
        if let Some(outbox) = ctx
            .get("outbox")
            .and_then(|outbox| outbox.clone().try_cast::<Array>())
        {
            for message in outbox {
                let Some(message) = message.try_cast::<Map>() else {
                    continue;
                };
                let to = message
                    .get("to")
                    .and_then(|to| to.as_int().ok())
                    .unwrap_or(-1);
                let function = message
                    .get("function")
                    .and_then(|name| name.clone().into_string().ok())
                    .unwrap_or_default();
                if function.is_empty() || self.messages.len() >= MAX_MESSAGES {
                    continue;
                }
                self.messages.push(Message {
                    to: u32::try_from(to).ok(),
                    function,
                    value: message.get("value").cloned().unwrap_or(Dynamic::UNIT),
                });
            }
        }
        let enabled = match ctx.get("enabled") {
            None => instance.enabled,
            Some(value) => value
                .clone()
                .try_cast::<bool>()
                .ok_or_else(|| Error("script enabled must be a bool".into()))?,
        };
        let shared = state_map(&ctx, "globals")?;
        let destroy = ctx
            .get("destroy")
            .and_then(|value| value.clone().try_cast::<bool>())
            .ok_or_else(|| Error("script destroy must be a bool".into()))?;
        let flag = |key: &str| -> Result<bool> {
            match ctx.get(key) {
                None => Ok(false),
                Some(value) => value
                    .clone()
                    .try_cast::<bool>()
                    .ok_or_else(|| Error(format!("script {key} must be a bool"))),
            }
        };
        let (play_sound, stop_sound) = (flag("play_sound")?, flag("stop_sound")?);
        let (play_particles, stop_particles) = (flag("play_particles")?, flag("stop_particles")?);
        let emit = match ctx.get("emit_particles") {
            None => 0,
            Some(value) => value
                .clone()
                .try_cast::<INT>()
                .filter(|count| (0..=i64::from(crate::particles::MAX_PARTICLES)).contains(count))
                .ok_or_else(|| Error("script emit_particles must be an integer 0..2000".into()))?
                as u32,
        };
        let stop_animation = flag("stop_animation")?;
        {
            use crate::ui_widgets::WidgetValue;
            let text_out = match (&text_in, ctx.get("text")) {
                (Some(before), Some(value)) => {
                    let text = value
                        .clone()
                        .into_string()
                        .map_err(|_| Error("script text must be a string".into()))?;
                    (text != *before).then(|| text.chars().take(16_384).collect::<String>())
                }
                _ => None,
            };
            let value_out = match (&value_in, ctx.get("value")) {
                (Some(before), Some(value)) => {
                    let after = match before {
                        WidgetValue::Flag(_) => {
                            value.clone().try_cast::<bool>().map(WidgetValue::Flag)
                        }
                        WidgetValue::Number(_) => value
                            .as_float()
                            .ok()
                            .or_else(|| value.as_int().ok().map(|v| v as FLOAT))
                            .filter(|v| v.is_finite())
                            .map(WidgetValue::Number),
                        WidgetValue::Text(_) => {
                            value.clone().into_string().ok().map(WidgetValue::Text)
                        }
                        WidgetValue::None => None,
                    }
                    .ok_or_else(|| Error("script value has the wrong type".into()))?;
                    (after != *before).then_some(after)
                }
                _ => None,
            };
            if (text_out.is_some() || value_out.is_some()) && self.widget_edits.len() < 4096 {
                self.widget_edits.push((instance.node, text_out, value_out));
            }
        }
        {
            use crate::media::MediaRequest;
            let mut requests = Vec::new();
            if video_in.is_some() {
                for (key, request) in [
                    ("stop_video", MediaRequest::StopVideo),
                    ("pause_video", MediaRequest::PauseVideo),
                    ("play_video", MediaRequest::PlayVideo),
                ] {
                    if flag(key)? {
                        requests.push(request);
                    }
                }
            }
            if director_in.is_some() {
                for (key, request) in [
                    ("stop_timeline", MediaRequest::StopTimeline),
                    ("pause_timeline", MediaRequest::PauseTimeline),
                    ("play_timeline", MediaRequest::PlayTimeline),
                ] {
                    if flag(key)? {
                        requests.push(request);
                    }
                }
            }
            for request in requests {
                if self.media.len() < MAX_SOUND_REQUESTS {
                    self.media.push((instance.node, request));
                }
            }
            if document_in {
                let texts = ui_map(&ctx, "ui_text", |value| {
                    let text = value.clone().into_string().ok().or_else(|| {
                        (value.is_int() || value.is_float() || value.is_bool())
                            .then(|| value.to_string())
                    })?;
                    Some(text.chars().take(1024).collect::<String>())
                })?;
                let shown = ui_map(&ctx, "ui_show", |value| value.clone().try_cast::<bool>())?;
                let values = ui_map(&ctx, "ui_value", |value| {
                    let value = value
                        .as_float()
                        .ok()
                        .or_else(|| value.as_int().ok().map(|v| v as FLOAT))
                        .or_else(|| value.as_bool().ok().map(|on| if on { 1.0 } else { 0.0 }))?;
                    value.is_finite().then_some(value.clamp(-1e9, 1e9))
                })?;
                if !texts.is_empty() || !shown.is_empty() || !values.is_empty() {
                    self.documents.push((
                        instance.node,
                        crate::media::DocumentEdit {
                            texts,
                            shown,
                            values,
                        },
                    ));
                }
            }
        }
        match ctx
            .get("join_player")
            .map(|value| value.clone().try_cast::<INT>())
        {
            None | Some(Some(-1)) => {}
            Some(Some(device)) if (0..crate::players::MAX_DEVICES as INT).contains(&device) => {
                if self.join_requests.len() < crate::players::MAX_DEVICES {
                    self.join_requests.push(device as usize);
                }
            }
            Some(_) => {
                return Err(Error(
                    "script join_player must be a device 0..4 or -1".into(),
                ))
            }
        }
        if let Some(before) = &destination_in {
            if let Some(value) = ctx.get("destination") {
                if value.to_string() != before.to_string()
                    || value.type_name() != before.type_name()
                {
                    let request = destination_request(value).ok_or_else(|| {
                        Error("script destination must be [x, y, z], an object id or ()".into())
                    })?;
                    self.destinations.push((instance.node, request));
                }
            }
        }
        {
            use crate::physics_runtime::PhysicsRequest;
            let vector = |key: &str| -> Result<Option<Vec3>> {
                match ctx.get(key) {
                    None => Ok(None),
                    Some(value) if value.is_unit() => Ok(None),
                    Some(value) => {
                        let items = value
                            .clone()
                            .try_cast::<Array>()
                            .filter(|items| items.len() == 3)
                            .ok_or_else(|| Error(format!("script {key} must be [x, y, z]")))?;
                        let mut out = [0.0f32; 3];
                        for (slot, item) in out.iter_mut().zip(items) {
                            let number = item
                                .as_float()
                                .ok()
                                .or_else(|| item.as_int().ok().map(|v| v as FLOAT))
                                .filter(|v| v.is_finite() && v.abs() <= 1e6)
                                .ok_or_else(|| Error(format!("script {key} must hold numbers")))?;
                            *slot = number;
                        }
                        Ok(Some(Vec3::from_array(out)))
                    }
                }
            };
            let node = instance.node;
            for (key, make) in [
                ("move", PhysicsRequest::Move as fn(Vec3) -> PhysicsRequest),
                ("simple_move", PhysicsRequest::SimpleMove),
                ("add_force", PhysicsRequest::Force),
                ("add_torque", PhysicsRequest::Torque),
            ] {
                if let Some(value) = vector(key)? {
                    self.physics.push((node, make(value)));
                }
            }
            if let Some(before) = physics_in {
                for (key, old, make) in [
                    (
                        "motor_torque",
                        before.motor_torque,
                        PhysicsRequest::Motor as fn(f32) -> PhysicsRequest,
                    ),
                    ("brake_torque", before.brake_torque, PhysicsRequest::Brake),
                    ("steer_angle", before.steer_angle, PhysicsRequest::Steer),
                ] {
                    let value = number(&ctx, key)?;
                    if !value.is_finite() || value.abs() > 1e7 {
                        return Err(Error(format!("script {key} is out of range")));
                    }
                    if value != old {
                        self.physics.push((node, make(value)));
                    }
                }
            }
        }
        match ctx.get("select") {
            None => {}
            Some(value) => match value.clone().try_cast::<INT>() {
                Some(-2) => {}
                Some(-1) => self.select_request = Some(None),
                Some(id) => {
                    let id = u32::try_from(id)
                        .map_err(|_| Error("script select must be an object id or -1".into()))?;
                    self.select_request = Some(Some(id));
                }
                None => return Err(Error("script select must be an object id or -1".into())),
            },
        }
        let play_animation = match ctx.get("play_animation") {
            None => String::new(),
            Some(value) => value
                .clone()
                .try_cast::<ImmutableString>()
                .filter(|name| name.chars().count() <= 128)
                .ok_or_else(|| Error("script play_animation must be a clip name (text)".into()))?
                .to_string(),
        };
        if next_position.iter().any(|value| value.abs() > 100_000.0) {
            return Err(Error("script position exceeds world limit".into()));
        }
        if let Some(mut body) = body {
            body.position = next_position;
            body.velocity = next_velocity;
            body.validate()?;
            let column = world
                .components_mut()
                .column_mut::<Body3d>(BODY_COMPONENT)?;
            *column
                .get_mut(object.entity)
                .ok_or_else(|| Error("missing script body".into()))? = body;
        } else if next_velocity != [0.0; 3] {
            return Err(Error("script velocity requires a physics body".into()));
        }
        let mut matrix = pose.authored;
        matrix.w_axis = glam::Vec4::W;
        matrix = Mat4::from_rotation_y(yaw.to_radians()) * matrix;
        matrix.w_axis = Vec3::from_array(next_position).extend(1.0);
        if let Some(pose) = self.poses.get_mut(&instance.node) {
            pose.pose = matrix;
            pose.yaw = yaw;
        }
        instance.state = state;
        instance.fields = fields;
        instance.enabled = enabled;
        self.shared = shared;
        let node = instance.node;
        for (wanted, action) in [
            (stop_particles, ParticleAction::Stop),
            (play_particles, ParticleAction::Play),
            (emit > 0, ParticleAction::Emit(emit)),
        ] {
            if wanted {
                if let Ok(mut requests) = self.particles.lock() {
                    if requests.len() >= MAX_SOUND_REQUESTS {
                        requests.pop_front();
                    }
                    requests.push_back(ParticleRequest { node, action });
                }
            }
        }
        {
            use crate::animators::{AnimationAction, AnimationRequest};
            let actions = [
                stop_animation.then_some(AnimationAction::Stop),
                (!play_animation.is_empty()).then_some(AnimationAction::Play(play_animation)),
            ];
            if let Ok(mut requests) = self.animations.lock() {
                for action in actions.into_iter().flatten() {
                    if requests.len() >= MAX_SOUND_REQUESTS {
                        requests.pop_front();
                    }
                    requests.push_back(AnimationRequest { node, action });
                }
            }
        }
        if stop_sound {
            request_sound(&self.sounds, node, false);
        }
        if play_sound {
            request_sound(&self.sounds, node, true);
        }
        if destroy && !self.destroying.contains(&node) {
            self.destroying.push(node);
        }
        Ok(())
    }
}

fn call(engine: &Engine, instance: &Instance, name: &str, args: impl FuncArgs) -> Result<Map> {
    engine
        .call_fn_with_options(
            CallFnOptions::new().eval_ast(false),
            &mut Scope::new(),
            &instance.ast,
            name,
            args,
        )
        .map_err(|error| {
            let mut text = error.to_string();
            let position = error.position();
            if !position.is_none() && !text.contains("(line ") {
                text = format!("{text} ({position})");
            }
            Error(format!(
                "{} (node {}): {text}",
                instance.path, instance.node
            ))
        })
}

/// Entries of a `ctx.ui_text` / `ctx.ui_show` map (element name to value).
fn ui_map<T>(
    ctx: &Map,
    key: &str,
    read: impl Fn(&Dynamic) -> Option<T>,
) -> Result<Vec<(String, T)>> {
    let Some(value) = ctx.get(key) else {
        return Ok(Vec::new());
    };
    let map = value
        .clone()
        .try_cast::<Map>()
        .ok_or_else(|| Error(format!("script {key} must be a map of element names")))?;
    if map.len() > crate::media::MAX_UI_OVERRIDES {
        return Err(Error(format!("script {key} has too many elements")));
    }
    map.iter()
        .map(|(name, value)| {
            read(value)
                .map(|value| (name.to_string(), value))
                .ok_or_else(|| Error(format!("script {key}.{name} has the wrong type")))
        })
        .collect()
}

fn number(ctx: &Map, key: &str) -> Result<f32> {
    let value = ctx
        .get(key)
        .cloned()
        .and_then(|value| {
            value
                .clone()
                .try_cast::<f32>()
                .or_else(|| value.try_cast::<INT>().map(|value| value as f32))
        })
        .filter(|value| value.is_finite());
    value.ok_or_else(|| Error(format!("script {key} must be a finite number")))
}

/// Whether a value may be kept between ticks: true/false, integers,
/// finite numbers, text up to 1024 bytes, function pointers, and arrays
/// and maps of those nested up to 4 deep, with at most 512 values in all.
fn bounded(value: &Dynamic, depth: usize, budget: &mut usize) -> bool {
    if *budget == 0 {
        return false;
    }
    *budget -= 1;
    if value.is::<bool>() || value.is::<INT>() || value.is::<rhai::FnPtr>() || value.is_unit() {
        return true;
    }
    if let Some(number) = value.clone().try_cast::<FLOAT>() {
        return number.is_finite();
    }
    if let Some(text) = value.clone().try_cast::<ImmutableString>() {
        return text.len() <= 1024;
    }
    if depth >= 4 {
        return false;
    }
    if let Some(items) = value.clone().try_cast::<Array>() {
        return items.iter().all(|item| bounded(item, depth + 1, budget));
    }
    if let Some(map) = value.clone().try_cast::<Map>() {
        return map
            .iter()
            .all(|(key, item)| key.len() <= 64 && bounded(item, depth + 1, budget));
    }
    false
}

/// `ctx.state`, `ctx.fields` or `ctx.globals` after a call: a map of at
/// most 64 entries of [`bounded`] values.
fn state_map(ctx: &Map, key: &str) -> Result<Map> {
    let map = ctx
        .get(key)
        .and_then(|value| value.clone().try_cast::<Map>())
        .ok_or_else(|| Error(format!("script {key} must be a map")))?;
    let mut budget = 512;
    if map.len() > 64
        || map
            .iter()
            .any(|(name, value)| name.len() > 64 || !bounded(value, 0, &mut budget))
    {
        return Err(Error(format!(
            "script {key} holds at most 64 entries and 512 values: numbers, true/false, text, function pointers, and arrays and maps of them up to 4 deep"
        )));
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn print_and_debug_reach_the_log_with_the_script_path() {
        let sink = LogSink::default();
        let engine = engine_with(Some(sink.clone()));
        let Compiled { ast, .. } = compile(
            &engine,
            "fn update(ctx) {\n print(\"hello\");\n debug(42);\n ctx }",
        )
        .unwrap();
        sink.set_current("Scripts/a.rhai");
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
        for _ in 0..MAX_LOG_LINES + 10 {
            sink.push(None, "x");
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
        let Compiled { ast, .. } = compile(&engine, "fn update(ctx) { loop { } ctx }").unwrap();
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
