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

pub const MAX_SCRIPTS: usize = 64;
pub const MAX_SOURCE_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug)]
pub struct ScriptSource {
    pub node: u32,
    pub path: String,
    pub source: String,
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
    engine.register_fn("position_of", |nodes: &mut Positions, id: INT| -> Array {
        u32::try_from(id)
            .ok()
            .and_then(|id| nodes.0.get(&id))
            .map(|p| p.iter().copied().map(Dynamic::from).collect())
            .unwrap_or_default()
    });
    engine
}

/// Optional script functions besides `update(ctx)`.
#[derive(Clone, Copy, Default)]
struct Hooks {
    start: bool,
    enter: bool,
    exit: bool,
}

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

fn compile(engine: &Engine, source: &str) -> Result<(AST, Hooks)> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error("script exceeds source byte limit".into()));
    }
    let mut ast = engine
        .compile(source)
        .map_err(|error| Error(error.to_string()))?;
    let has_update = ast
        .iter_functions()
        .any(|f| f.name == "update" && f.params.len() == 1);
    let has = |name: &str, params: usize| {
        ast.iter_functions()
            .any(|f| f.name == name && f.params.len() == params)
    };
    let hooks = Hooks {
        start: has("start", 1),
        enter: has("on_enter", 2),
        exit: has("on_exit", 2),
    };
    if !has_update {
        return Err(Error("script requires fn update(ctx) returning ctx".into()));
    }
    ast.clear_statements();
    Ok((ast, hooks))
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

pub(crate) struct Instance {
    pub(crate) node: u32,
    path: String,
    ast: AST,
    hooks: Hooks,
    /// Functions taking (ctx, event).
    handlers: std::collections::BTreeSet<String>,
    started: bool,
    authored: Mat4,
    pose: Mat4,
    yaw: f32,
    pub(crate) state: Map,
}

pub(crate) struct Behaviors {
    engine: Engine,
    pub(crate) instances: Vec<Instance>,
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
    pub(crate) fn new(scene: &Scene, sources: &[ScriptSource]) -> Result<Self> {
        if sources.len() > MAX_SCRIPTS {
            return Err(Error("too many script components".into()));
        }
        let log = LogSink::default();
        let engine = engine_with(Some(log.clone()));
        let mut instances = Vec::new();
        for source in sources {
            if instances
                .iter()
                .any(|instance: &Instance| instance.node == source.node)
            {
                return Err(Error("one script per node".into()));
            }
            let authored = scene.world_matrix(source.node)?;
            let (ast, hooks) = compile(&engine, &source.source)
                .map_err(|error| Error(format!("{}: {error}", source.path)))?;
            instances.push(Instance {
                node: source.node,
                path: source.path.clone(),
                handlers: handlers(&ast),
                ast,
                hooks,
                started: false,
                authored,
                pose: authored,
                yaw: 0.0,
                state: Map::new(),
            });
        }
        instances.sort_by_key(|instance| instance.node);
        Ok(Self {
            engine,
            instances,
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

    /// Whether the script on `node` has `function(ctx, event)`.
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
        if let Some(instance) = self
            .instances
            .iter_mut()
            .find(|instance| instance.node == node)
        {
            instance.pose = matrix;
            let forward = matrix.z_axis.truncate();
            if forward.x.abs() + forward.z.abs() > 1e-6 {
                instance.yaw = forward.x.atan2(forward.z).to_degrees().rem_euclid(360.0);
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
        self.instances
            .iter()
            .find(|instance| instance.node == node)
            .map(|instance| instance.pose)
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
        for instance in &mut self.instances {
            instance.started = false;
            instance.pose = instance.authored;
            instance.yaw = 0.0;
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
        let ScriptEvents {
            calls,
            status,
            players,
            ui,
            navigation,
            physics,
            media,
            widgets,
        } = events;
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
        let node_of = |entity: u32| {
            objects
                .iter()
                .find(|object| object.entity == entity)
                .map(|object| object.node as INT)
        };
        for instance in &mut self.instances {
            self.log.set_current(&instance.path);
            let Some(object) = objects.iter().find(|object| object.node == instance.node) else {
                return Err(Error("missing scripted object".into()));
            };
            if world.get(object.entity).is_err() {
                continue;
            }
            let body = world
                .components()
                .column::<Body3d>(BODY_COMPONENT)?
                .get(object.entity)
                .cloned();
            let position = body
                .as_ref()
                .map_or(instance.pose.w_axis.truncate().to_array(), |body| {
                    body.position
                });
            let velocity = body.as_ref().map_or([0.0; 3], |body| body.velocity);
            let (mut touching, mut entered, mut exited) =
                (Array::new(), Array::new(), Array::new());
            let entity = object.entity;
            for event in self.contacts.events() {
                if !event.pair.contains(entity) {
                    continue;
                }
                let other = if event.pair.a == entity {
                    event.pair.b
                } else {
                    event.pair.a
                };
                let Some(other) = node_of(other) else {
                    continue;
                };
                match event.phase {
                    ContactPhase::Begin => {
                        entered.push(Dynamic::from(other));
                        touching.push(Dynamic::from(other));
                    }
                    ContactPhase::Stay => touching.push(Dynamic::from(other)),
                    ContactPhase::End => exited.push(Dynamic::from(other)),
                }
            }
            let mut ctx = Map::new();
            for (name, value) in [
                ("x", position[0]),
                ("y", position[1]),
                ("z", position[2]),
                ("vx", velocity[0]),
                ("vy", velocity[1]),
                ("vz", velocity[2]),
                ("yaw", instance.yaw),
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
            ctx.insert("globals".into(), Dynamic::from(self.shared.clone()));
            ctx.insert("touching".into(), Dynamic::from(touching));
            // A Player Input object reads its own device.
            let player = players.and_then(|players| players.player(instance.node));
            if let (Some(players), Some(actions)) = (players.filter(|_| player.is_some()), actions)
            {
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
            if !instance.started && instance.hooks.start {
                ctx = call(&self.engine, instance, "start", (ctx,))?;
            }
            if instance.hooks.enter {
                for other in entered {
                    ctx = call(&self.engine, instance, "on_enter", (ctx, other))?;
                }
            }
            if instance.hooks.exit {
                for other in exited {
                    ctx = call(&self.engine, instance, "on_exit", (ctx, other))?;
                }
            }
            for event in calls.iter().filter(|call| call.node == instance.node) {
                if instance.handlers.contains(&event.function) {
                    ctx = call(
                        &self.engine,
                        instance,
                        &event.function,
                        (ctx, argument(&event.argument)),
                    )?;
                }
            }
            ctx = call(&self.engine, instance, "update", (ctx,))?;
            let next_position = [number(&ctx, "x")?, number(&ctx, "y")?, number(&ctx, "z")?];
            let next_velocity = [
                number(&ctx, "vx")?,
                number(&ctx, "vy")?,
                number(&ctx, "vz")?,
            ];
            let yaw = number(&ctx, "yaw")?.rem_euclid(360.0);
            let state = state_map(&ctx, "state")?;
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
            let (play_particles, stop_particles) =
                (flag("play_particles")?, flag("stop_particles")?);
            let emit = match ctx.get("emit_particles") {
                None => 0,
                Some(value) => value
                    .clone()
                    .try_cast::<INT>()
                    .filter(|count| {
                        (0..=i64::from(crate::particles::MAX_PARTICLES)).contains(count)
                    })
                    .ok_or_else(|| {
                        Error("script emit_particles must be an integer 0..2000".into())
                    })? as u32,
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
                            .or_else(|| {
                                value.as_bool().ok().map(|on| if on { 1.0 } else { 0.0 })
                            })?;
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
                                    .ok_or_else(|| {
                                        Error(format!("script {key} must hold numbers"))
                                    })?;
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
                        let id = u32::try_from(id).map_err(|_| {
                            Error("script select must be an object id or -1".into())
                        })?;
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
                    .ok_or_else(|| {
                        Error("script play_animation must be a clip name (text)".into())
                    })?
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
            let mut pose = instance.authored;
            pose.w_axis = glam::Vec4::W;
            pose = Mat4::from_rotation_y(yaw.to_radians()) * pose;
            pose.w_axis = Vec3::from_array(next_position).extend(1.0);
            instance.pose = pose;
            instance.yaw = yaw;
            instance.state = state;
            instance.started = true;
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
            if destroy {
                world.despawn(object.entity)?;
            }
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

fn state_map(ctx: &Map, key: &str) -> Result<Map> {
    let map = ctx
        .get(key)
        .and_then(|value| value.clone().try_cast::<Map>())
        .ok_or_else(|| Error(format!("script {key} must be a map")))?;
    if map.len() > 32
        || map.iter().any(|(key, value)| {
            key.len() > 64
                || !(value.is::<bool>()
                    || value.is::<INT>()
                    || value
                        .clone()
                        .try_cast::<f32>()
                        .is_some_and(|value| value.is_finite())
                    || value
                        .clone()
                        .try_cast::<ImmutableString>()
                        .is_some_and(|value| value.len() <= 256))
        })
    {
        return Err(Error(
            "script state supports at most 32 bounded scalar values".into(),
        ));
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
        let (ast, _) = compile(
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
        let (ast, _) = compile(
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
        assert!(validate_source("fn start(ctx) { ctx }").is_err());
        assert!(validate_source("fn update(ctx) { let x = ; }").is_err());
        let engine = engine();
        let (ast, _) = compile(&engine, "fn update(ctx) { loop { } ctx }").unwrap();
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
