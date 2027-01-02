//! What scripts reach: the running scene, every script's data and the
//! requests to the host, behind one lock. [`crate::behaviors::Behaviors`]
//! lends the scene to it for the time scripts run, so reads and writes
//! take effect at once; [`crate::script_api`] is the script-facing side.
use crate::behaviors::{
    EventStatus, Instance, LogSink, Message, ParticleAction, ParticleRequest, SoundRequest,
    MAX_SOUND_REQUESTS,
};
use crate::dynamic_mesh::MeshRef;
use crate::physics_runtime::PhysicsRequest;
use crate::saves::Saved;
use crate::script_fields::json_to_dynamic;
use crate::script_math::{
    color, fail, from_degrees, look_rotation, number, rotation, to_degrees, vector, Color, Outcome,
    Random, Tone,
};
use crate::stage::{DebugLine, Stage, MAX_DEBUG_LINES};
use axiom_core::fog::{Fog, FogKind};
use axiom_physics::{queries, Body3d};
use glam::{Mat4, Quat, Vec2, Vec3};
use rhai::{Array, Dynamic, ImmutableString, Map, FLOAT, INT};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub(crate) type Cell = Arc<Mutex<Host>>;

pub(crate) fn lock(cell: &Cell) -> MutexGuard<'_, Host> {
    cell.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Most waiting timers and routines.
pub const MAX_TIMERS: usize = 4096;
/// Most saved values and their size as text.
pub const MAX_SAVES: usize = 1024;
const MAX_SAVE_BYTES: usize = 64 * 1024;

/// Contacts of one object this tick: other object ids, and whether the
/// pair involves a trigger.
#[derive(Default, Clone)]
pub(crate) struct ObjectContacts {
    pub touching: Vec<INT>,
    pub entered: Vec<(INT, bool)>,
    pub stayed: Vec<(INT, bool)>,
    pub exited: Vec<(INT, bool)>,
}

/// What this tick gives every script.
#[derive(Default)]
pub(crate) struct Frame {
    pub input: Vec2,
    pub values: Map,
    pub pressed: Map,
    pub released: Map,
    /// The action state, for objects with a device of their own.
    pub actions: Option<axiom_input::InputState>,
    /// `frame_update` runs, not a tick.
    pub between_ticks: bool,
    pub contacts: BTreeMap<u32, ObjectContacts>,
    pub status: EventStatus,
}

/// A function to call later: `ctx.after`, `ctx.every` and routines.
#[derive(Clone)]
pub(crate) struct Timer {
    pub script: usize,
    pub function: String,
    pub value: Dynamic,
    pub due: f64,
    pub every: Option<f32>,
    /// The step of a routine (`ctx.run`).
    pub step: Option<INT>,
}

/// Something only the host can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRequest {
    Quit,
    /// Start the scene of this project file (`ctx.load_scene`).
    LoadScene(String),
}

/// `ctx.play_one_shot(volume)`: the object's clip once more, over the
/// sound already playing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OneShot {
    pub node: u32,
    pub volume: f32,
}

#[derive(Default)]
pub(crate) struct Host {
    pub stage: Stage,
    pub scripts: Vec<Instance>,
    pub globals: Map,
    /// See [`Instance::room`].
    pub globals_room: usize,
    pub messages: Vec<Message>,
    /// Objects to destroy at the end of the phase, and later.
    pub destroying: Vec<u32>,
    pub doomed: Vec<(f64, u32)>,
    pub timers: Vec<Timer>,
    /// Lifecycle calls owed by switches made through a property.
    pub owed: Vec<(usize, &'static str)>,
    pub frame: Frame,
    pub sounds: VecDeque<SoundRequest>,
    pub one_shots: VecDeque<OneShot>,
    pub particles: VecDeque<ParticleRequest>,
    pub select_request: Option<Option<u32>>,
    pub join_requests: Vec<usize>,
    pub random: Random,
    pub saves: crate::saves::Saves,
    pub net: crate::script_net::Net,
    pub requests: Vec<HostRequest>,
    /// The scene the host gets ready while this one goes on.
    pub loading: Option<String>,
    /// Script calls inside script calls now.
    pub depth: usize,
    /// The script the error on its way up started in.
    pub failed: Option<usize>,
    /// A script that fails is switched off and the game goes on.
    pub forgiving: bool,
    pub log: LogSink,
    /// What the lists and meshes of scripts take.
    pub memory: crate::buffers::Memory,
    /// Values on `ctx` of calls that are over: used for the next ones.
    pub locals: Vec<Arc<std::sync::Mutex<Map>>>,
    /// The tick it was told that a mesh found no room.
    pub refused_at: Option<u64>,
    /// Objects a script was told of that no speed moves them.
    pub speeds_refused: std::collections::BTreeSet<u32>,
    /// Clips an Animator was asked for and does not have.
    pub unknown_clips: std::collections::BTreeSet<(u32, String)>,
    /// The game's modules by the path scripts name, and what runs in the
    /// background.
    #[cfg(feature = "modules")]
    pub modules: BTreeMap<String, Arc<crate::modules::GameModule>>,
    /// Functions to call when floors are baked.
    pub nav_calls: Vec<(crate::nav_build::NavBuild, usize, String)>,
    #[cfg(feature = "modules")]
    pub jobs: Vec<crate::modules::Waiting>,
    /// Who builds more objects, what is being built, and what of the built
    /// others still have to take in.
    pub supplier: Option<Arc<dyn crate::growth::Supplier>>,
    pub preparer: Option<crate::growth::Preparer>,
    pub growing: Vec<crate::growth::Growing>,
    /// Prefabs to build in the background from the first tick on.
    pub stock: Vec<(String, usize)>,
    /// How often a script waited for objects.
    pub build_waits: u32,
    pub clips: crate::script_animation::ClipLoads,
    /// The first id for the objects of the next build.
    /// Clips that were asked for while files were read, and objects clips
    /// change that are not there: each is told of once.
    pub awaited_clips: std::collections::BTreeSet<(u32, String)>,
    pub lost_values: std::collections::BTreeSet<(String, String)>,
    pub next_node: u32,
    /// Builds took some since the last one was over.
    pub took_ids: bool,
    /// Pools nothing more can be built for, once told about.
    pub barren: std::collections::BTreeSet<String>,
    pub rest: Vec<crate::growth::Rest>,
    pub growth: Vec<crate::growth::Growth>,
    /// Scenes on their way in and in the game.
    pub scenes: Vec<crate::script_growth::SceneRef>,
    /// Indices of the scripts in the order they run, for as many as there
    /// were when it was worked out.
    pub order: Arc<Vec<usize>>,
}

/// A file of the project as scripts name it; `()` is the object's own.
pub(crate) fn file(key: &str, value: &Dynamic) -> Outcome<Option<Arc<str>>> {
    if value.is_unit() {
        return Ok(None);
    }
    let Ok(path) = value.clone().into_immutable_string() else {
        return fail(format!("{key} must be the path of a file, or ()"));
    };
    let inside = std::path::Path::new(path.as_str())
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));
    if path.len() > 256 || !inside || path.contains(['\\', ':', '\0']) {
        return fail(format!("{key} must be the path of a file in the project"));
    }
    Ok(Some(Arc::from(path.as_str())))
}

/// Properties of any object: `ctx.x` is the script's own, `other.x` that
/// of an object id.
pub const OBJECT_KEYS: &[&str] = &[
    "x",
    "y",
    "z",
    "position",
    "rotation",
    "orientation",
    "scale",
    "yaw",
    "local_position",
    "local_rotation",
    "local_scale",
    "forward",
    "right",
    "up",
    "id",
    "name",
    "tag",
    "active",
    "smooth",
    "in_game",
    "parent",
    "root",
    "children",
    "vx",
    "vy",
    "vz",
    "velocity",
    "angular_velocity",
    "has_body",
    "dynamic",
    "kinematic",
    "mass",
    "gravity_scale",
    "damping",
    "angular_damping",
    "friction",
    "bounciness",
    "trigger",
    "layers",
    "freeze_rotation",
    "visible",
    "emission",
    "shader_values",
    "typing",
    "color",
    "alpha",
    "picture",
    "fill",
    "interactable",
    "font",
    "font_size",
    "ui_position",
    "ui_size",
    "ui_scale",
    "ui_rotation",
    "ui_anchors",
    "mesh",
    "model",
    "material",
    "collider_mesh",
    "collider_ready",
    "light_on",
    "light_color",
    "light_intensity",
    "light_range",
    "light_angle",
    "fov",
    "front_fov",
    "ortho_size",
    "near",
    "far",
    "in_front",
    "sound_group",
    "background",
    "volume",
    "pitch",
    "clip",
    "text",
    "value",
    "destination",
    "remaining_distance",
    "has_path",
    "on_link",
    "on_navmesh",
    "agent_speed",
    "is_grounded",
    "controller_velocity",
    "controller_height",
    "controller_snap",
    "controller_center",
    "rpm",
    "wheel_grounded",
    "motor_torque",
    "brake_torque",
    "steer_angle",
    "video_time",
    "video_length",
    "video_playing",
    "timeline_time",
    "timeline_length",
    "timeline_playing",
    "animation",
];

/// Requests written as properties: `ctx.play_sound = true`.
pub const REQUEST_KEYS: &[&str] = &[
    "play_sound",
    "stop_sound",
    "play_particles",
    "stop_particles",
    "emit_particles",
    "play_animation",
    "stop_animation",
    "animation_speed",
    "play_video",
    "pause_video",
    "stop_video",
    "play_timeline",
    "pause_timeline",
    "stop_timeline",
    "ui_text",
    "ui_show",
    "ui_value",
];

/// Properties of the running script and the game: only on `ctx`.
pub const CTX_KEYS: &[&str] = &[
    "state",
    "fields",
    "globals",
    "enabled",
    "slot",
    "dt",
    "time",
    "real_time",
    "frame",
    "time_scale",
    "game_values",
    "fog",
    "input_x",
    "input_z",
    "input",
    "pressed",
    "released",
    "actions",
    "listening",
    "mouse",
    "mouse_x",
    "mouse_y",
    "mouse_dx",
    "mouse_dy",
    "scroll",
    "cursor_visible",
    "cursor_locked",
    "nodes",
    "touching",
    "entered",
    "exited",
    "contact",
    "player",
    "joined",
    "device",
    "join_player",
    "screen",
    "rect",
    "hovered",
    "selected",
    "select",
    "destroy",
    "move",
    "simple_move",
    "add_force",
    "add_torque",
    "fullscreen",
    "window_size",
    "vsync",
    "fps_limit",
    "fps",
    "shadow_quality",
    "master_volume",
    "texture_quality",
    "antialiasing",
    "reflections",
    "shadow_distance",
    "date",
    "unix_time",
    "loading_scene",
    "net",
    "typed",
    "memory_used",
    "memory_limit",
];

fn array(values: &[f32]) -> Dynamic {
    Dynamic::from(values.iter().map(|v| Dynamic::from(*v)).collect::<Array>())
}

fn vec(value: Vec3) -> Dynamic {
    Dynamic::from(value)
}

fn rgb(value: [f32; 3]) -> Dynamic {
    Dynamic::from(Color::plain([value[0], value[1], value[2], 1.0]))
}

fn id(stage: &Stage, node: Option<u32>) -> Dynamic {
    Dynamic::from(node.map_or(-1, |node| stage.id_of(node)))
}

fn heading(matrix: Mat4) -> f32 {
    let forward = matrix.z_axis.truncate();
    if forward.x.abs() + forward.z.abs() > 1e-6 {
        forward.x.atan2(forward.z).to_degrees()
    } else {
        0.0
    }
}

pub(crate) fn want<T>(key: &str, what: &str, value: &Dynamic, found: Option<T>) -> Outcome<T> {
    found.map_or_else(
        || {
            fail(format!(
                "{key} must be {what}, not {}",
                crate::script_math::told(value)
            ))
        },
        Ok,
    )
}

fn want_number(key: &str, value: &Dynamic) -> Outcome<f32> {
    want(key, "a finite number", value, number(value))
}

fn want_vector(key: &str, value: &Dynamic) -> Outcome<Vec3> {
    want(key, "vec3(x, y, z)", value, vector(value))
}

fn want_flag(key: &str, value: &Dynamic) -> Outcome<bool> {
    want(key, "true or false", value, value.as_bool().ok())
}

fn want_color(key: &str, value: &Dynamic) -> Outcome<[f32; 3]> {
    let [r, g, b, _] = want(key, "a color(r, g, b)", value, color(value))?;
    if [r, g, b].iter().any(|v| !(0.0..=16.0).contains(v)) {
        return fail(format!("{key} parts are 0…1"));
    }
    Ok([r, g, b])
}

/// `ctx.fog = #{ density: 0.02 }`: what is not said stays, and the fog is on
/// unless `enabled` says otherwise.
fn want_fog(mut fog: Fog, value: &Dynamic) -> Outcome<Fog> {
    let map = value.read_lock::<Map>();
    let Some(map) = map.as_deref() else {
        return fail(format!(
            "fog must be a map like #{{ density: 0.02 }}, not {}",
            value.type_name()
        ));
    };
    fog.enabled = true;
    for (key, value) in map {
        let name = format!("fog.{key}");
        match key.as_str() {
            "enabled" => fog.enabled = want_flag(&name, value)?,
            "color" => fog.color = want_color(&name, value)?,
            "density" => fog.density = want_number(&name, value)?,
            "start" => fog.start = want_number(&name, value)?,
            "end" => fog.end = want_number(&name, value)?,
            "kind" => {
                let text = value.clone().into_string().unwrap_or_default();
                let Some(kind) = FogKind::named(&text) else {
                    let names = FogKind::NAMES.map(|(name, _)| name).join(", ");
                    return fail(format!("fog.kind is one of {names}, not {value}"));
                };
                fog.kind = kind;
            }
            _ => {
                return fail(format!(
                    "fog has no {key}; it has enabled, kind, color, density, start, end"
                ))
            }
        }
    }
    fog.validate().or_else(|error| fail(error.0))?;
    Ok(fog)
}

/// Whether two single values (not lists) are the same.
fn same(a: &Dynamic, b: &Dynamic) -> bool {
    fn equal<T: Clone + Send + Sync + PartialEq + 'static>(a: &Dynamic, b: &Dynamic) -> bool {
        a.clone()
            .try_cast::<T>()
            .is_some_and(|a| b.clone().try_cast::<T>().is_some_and(|b| a == b))
    }
    (a.is_unit() && b.is_unit())
        || equal::<FLOAT>(a, b)
        || equal::<INT>(a, b)
        || equal::<bool>(a, b)
        || equal::<ImmutableString>(a, b)
        || equal::<Vec3>(a, b)
        || equal::<Quat>(a, b)
        || equal::<Color>(a, b)
}

/// A write to a value scripts only read: refused, unless it is a list or
/// the value itself (Rhai writes them back after `ctx.touching.len()`).
fn read_only(key: &str, value: &Dynamic, now: Option<&Dynamic>) -> Outcome<()> {
    let single = value.is_unit()
        || value.is::<FLOAT>()
        || value.is::<INT>()
        || value.is::<bool>()
        || value.is::<ImmutableString>()
        || value.is::<Vec3>();
    if single && !now.is_some_and(|now| same(now, value)) {
        return fail(format!("{key} can only be read"));
    }
    Ok(())
}

/// An engine error inside a script.
pub(crate) fn told<T>(result: axiom_core::Result<T>) -> Outcome<T> {
    result.or_else(|error| fail(error.to_string()))
}

/// A hit among those of many rays.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ManyHit {
    /// -1 for a collider that is of no object.
    pub id: INT,
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

impl Host {
    /// The object an id names: in the game, or switched off.
    pub fn at(&self, node: INT) -> Outcome<usize> {
        let known = self.stage.node_of(node);
        let index = known
            .and_then(|node| self.stage.index.get(&node).copied())
            .filter(|&index| !self.stage.destroyed(index));
        match index {
            Some(index) => Ok(index),
            None if node < 0 => fail(format!(
                "there is no such object (its id is {node}: find and instantiate return -1 for none)"
            )),
            None => fail(format!(
                "object {} is not in the game: it was destroyed (ctx.exists(id) tells)",
                node as u32
            )),
        }
    }

    pub fn node(&self, index: usize) -> u32 {
        self.stage.objects[index].node
    }

    /// A point: `vec3(…)`, `[x, y, z]` or where an object is.
    pub fn point(&self, name: &str, value: &Dynamic) -> Outcome<Vec3> {
        if let Ok(node) = value.as_int() {
            let index = self.at(node)?;
            return Ok(self.stage.world_of(index).w_axis.truncate());
        }
        want(name, "vec3(x, y, z) or an object id", value, vector(value))
    }

    /// Cameras and lights look along −Z, other objects along +Z.
    fn facing(&self, index: usize) -> f32 {
        let looks_back = self
            .stage
            .looks
            .get(&self.node(index))
            .is_some_and(|look| look.camera.is_some() || look.light.is_some());
        if looks_back {
            -1.0
        } else {
            1.0
        }
    }

    pub fn world_rotation(&self, index: usize) -> Quat {
        self.stage
            .world_of(index)
            .to_scale_rotation_translation()
            .1
            .normalize()
    }

    /// `forward`, `right` or `up` of an object.
    fn direction(&self, index: usize, key: &str) -> Vec3 {
        let turn = self.world_rotation(index);
        let forward = turn * Vec3::Z * self.facing(index);
        let up = turn * Vec3::Y;
        match key {
            "forward" => forward,
            "up" => up,
            _ => forward.cross(up),
        }
    }

    pub fn set_position(&mut self, index: usize, to: Vec3) -> Outcome<()> {
        let mut world = self.stage.world_of(index);
        world.w_axis = to.extend(1.0);
        // It is looked at there.
        told(self.stage.set_world(index, world))
    }

    /// `x`, `y` or `z` of an object: by far the most asked for.
    pub fn axis(&self, index: usize, axis: usize) -> Dynamic {
        Dynamic::from_float(self.stage.world_of(index).w_axis[axis])
    }

    pub fn set_axis(&mut self, index: usize, axis: usize, value: &Dynamic) -> Outcome<()> {
        let to = want_number(["x", "y", "z"][axis], value)?;
        let mut world = self.stage.world_of(index);
        // `ctx.position.x.to_string()` writes the unchanged value back.
        if world.w_axis[axis] == to {
            return Ok(());
        }
        world.w_axis[axis] = to;
        told(self.stage.set_world(index, world))
    }

    pub fn set_point(&mut self, index: usize, value: &Dynamic) -> Outcome<()> {
        let to = self.point("position", value)?;
        let mut world = self.stage.world_of(index);
        if world.w_axis.truncate() == to {
            return Ok(());
        }
        world.w_axis = to.extend(1.0);
        told(self.stage.set_world(index, world))
    }

    /// Put many objects somewhere: three numbers for each.
    pub fn set_positions(
        &mut self,
        ids: impl ExactSizeIterator<Item = Outcome<INT>>,
        places: &[f32],
    ) -> Outcome<()> {
        let count = ids.len();
        if places.len() != count * 3 {
            return fail(format!(
                "set_positions wants three numbers for each of {count} objects, {} in all, not {}",
                count * 3,
                places.len()
            ));
        }
        for (id, place) in ids.zip(places.as_chunks::<3>().0) {
            let index = self.at(id?)?;
            self.set_position(index, Vec3::from_array(*place))?;
        }
        Ok(())
    }

    /// Where many objects are, three numbers for each.
    pub fn positions(
        &self,
        ids: impl ExactSizeIterator<Item = Outcome<INT>>,
        places: &mut [f32],
    ) -> Outcome<()> {
        let count = ids.len();
        if places.len() != count * 3 {
            return fail(format!(
                "get_positions writes three numbers for each of {count} objects, {} in all, not {}",
                count * 3,
                places.len()
            ));
        }
        for (id, place) in ids.zip(places.as_chunks_mut::<3>().0) {
            let index = self.at(id?)?;
            *place = self.stage.world_of(index).w_axis.truncate().to_array();
        }
        Ok(())
    }

    /// The closest hit of many rays at once: three numbers of a start and of
    /// a direction for each. One without a direction hits nothing.
    pub fn raycast_many(
        &self,
        from: &[f32],
        ways: &[f32],
        distance: f32,
        filter: queries::Filter,
    ) -> Outcome<Vec<Option<ManyHit>>> {
        if !from.len().is_multiple_of(3) || from.len() != ways.len() {
            return fail(format!(
                "raycast_many wants three numbers of a start and three of a direction for each ray, not {} and {}",
                from.len(),
                ways.len()
            ));
        }
        let distance = distance.clamp(0.001, queries::MAX_DISTANCE);
        let filter = queries::Filter {
            skip_inside: true,
            ..filter
        };
        let mut rays = Vec::with_capacity(from.len() / 3);
        // Which ray each of them is: some go nowhere.
        let mut places = Vec::new();
        let all = from.as_chunks::<3>().0.iter().zip(ways.as_chunks::<3>().0);
        for (at, (from, way)) in all.enumerate() {
            let way = Vec3::from_array(*way);
            if way.length_squared() < 1e-12 {
                continue;
            }
            places.push(at);
            rays.push(queries::Ray {
                origin: *from,
                direction: way.normalize().to_array(),
                distance,
                filter,
            });
        }
        let hits = told(queries::raycast_many(&self.stage.world, &rays))?;
        let mut found = vec![None; from.len() / 3];
        for (at, hit) in places.into_iter().zip(hits) {
            found[at] = hit.map(|hit| ManyHit {
                id: self
                    .stage
                    .owner_of(hit.id)
                    .map_or(-1, |node| self.stage.id_of(node)),
                distance: hit.distance as f32,
                point: hit.position.map(|part| part as f32),
                normal: hit.normal.map(|part| part as f32),
            });
        }
        Ok(found)
    }

    /// What a module's rays may hit: everything on these layers but one object.
    #[cfg(feature = "modules")]
    pub fn module_filter(&self, ignore: INT, layers: u32, triggers: bool) -> queries::Filter {
        let ignored = self.stage.node_of(ignore);
        queries::Filter {
            exclude: ignored.and_then(|node| self.stage.entities.get(&node).copied()),
            layers,
            solid_only: !triggers,
            ..Default::default()
        }
    }

    pub fn set_rotation(&mut self, index: usize, turn: Quat) -> Outcome<()> {
        let (scale, _, position) = self.stage.world_of(index).to_scale_rotation_translation();
        let world = Mat4::from_scale_rotation_translation(scale, turn.normalize(), position);
        told(self.stage.set_world(index, world))
    }

    fn yaw(&self, index: usize) -> f32 {
        let object = &self.stage.objects[index];
        let world = self.stage.world_of(index);
        let turn = world.to_scale_rotation_translation().1;
        match object.yaw {
            Some((at, yaw)) if at.dot(turn).abs() > 0.999_999 => yaw,
            _ => (heading(world) - heading(object.authored.matrix)).rem_euclid(360.0),
        }
    }

    fn set_yaw(&mut self, index: usize, yaw: f32) -> Outcome<()> {
        let yaw = yaw.rem_euclid(360.0);
        let turn = self.world_rotation(index);
        let by = Quat::from_rotation_y((yaw - self.yaw(index)).to_radians());
        let next = (by * turn).normalize();
        self.set_rotation(index, next)?;
        self.stage.objects[index].yaw = Some((next, yaw));
        Ok(())
    }

    fn set_scale(&mut self, index: usize, scale: Vec3) -> Outcome<()> {
        if scale.abs().min_element() < 1e-4 || scale.abs().max_element() > 10_000.0 {
            return fail("scale parts are 0.0001…10000");
        }
        let (old, turn, position) = self.stage.world_of(index).to_scale_rotation_translation();
        let world = Mat4::from_scale_rotation_translation(scale, turn, position);
        // In the axes of the body: a capsule may lie along another one.
        let ratio = (self.stage.objects[index].body_rotation * (scale / old)).abs();
        // The collider grows with its object.
        if ratio.is_finite() && self.stage.body(index).is_some() {
            use axiom_physics::ColliderShape;
            told(self.stage.edit_body(index, |body| {
                let by = match body.shape {
                    ColliderShape::Box => ratio,
                    ColliderShape::Sphere => Vec3::splat(ratio.max_element()),
                    ColliderShape::Capsule => {
                        let round = ratio.x.max(ratio.z);
                        Vec3::new(round, ratio.y, round)
                    }
                    ColliderShape::Mesh
                    | ColliderShape::Terrain
                    | ColliderShape::Convex
                    | ColliderShape::None => Vec3::ONE,
                };
                body.half_extents = (Vec3::from_array(body.half_extents) * by).to_array();
            }))?;
            self.stage.objects[index].body_offset *= ratio;
        }
        told(self.stage.set_world(index, world))
    }

    /// Turn an object to look at a point.
    pub fn look_at(&mut self, index: usize, point: Vec3) -> Outcome<()> {
        let from = self.stage.world_of(index).w_axis.truncate();
        let to = (point - from) * self.facing(index);
        if to.length_squared() < 1e-10 {
            return Ok(());
        }
        self.set_rotation(index, look_rotation(to, Vec3::Y))
    }

    /// A property of an object; None for an unknown name, `()` when the
    /// object lacks that component.
    pub fn object_get(&self, index: usize, key: &str) -> Option<Dynamic> {
        let stage = &self.stage;
        let object = &stage.objects[index];
        let node = object.node;
        let position = || stage.world_of(index).w_axis.truncate();
        let id = |node: Option<u32>| id(stage, node);
        let maybe = |value: Option<Dynamic>| value.unwrap_or(Dynamic::UNIT);
        let body = || stage.body(index);
        let of_body = |read: fn(&Body3d) -> Dynamic| maybe(body().map(read));
        let look = stage.looks.get(&node);
        Some(match key {
            "x" => Dynamic::from(position().x),
            "y" => Dynamic::from(position().y),
            "z" => Dynamic::from(position().z),
            "position" => vec(position()),
            "orientation" => Dynamic::from(self.world_rotation(index)),
            "rotation" => vec(to_degrees(self.world_rotation(index))),
            "scale" => vec(stage.world_of(index).to_scale_rotation_translation().0),
            "yaw" => Dynamic::from(self.yaw(index)),
            "local_position" => vec(stage.local_of(index).w_axis.truncate()),
            "local_rotation" => vec(to_degrees(
                stage
                    .local_of(index)
                    .to_scale_rotation_translation()
                    .1
                    .normalize(),
            )),
            "local_scale" => vec(stage.local_of(index).to_scale_rotation_translation().0),
            "forward" | "right" | "up" => vec(self.direction(index, key)),
            "id" => id(Some(node)),
            "name" => Dynamic::from(ImmutableString::from(object.name.as_str())),
            "tag" => Dynamic::from(ImmutableString::from(object.tag.as_str())),
            "active" => Dynamic::from(object.active),
            "smooth" => Dynamic::from(!stage.smooth.rough.contains(&node)),
            "in_game" => Dynamic::from(stage.alive(index)),
            "parent" => id(object.parent.map(|parent| stage.objects[parent].node)),
            "root" => {
                let mut top = index;
                while let Some(parent) = stage.objects[top].parent {
                    top = parent;
                }
                id(Some(stage.objects[top].node))
            }
            "children" => Dynamic::from(
                object
                    .children
                    .iter()
                    .map(|&child| &stage.objects[child])
                    .filter(|child| child.extra_of.is_none())
                    .filter(|child| {
                        stage.world.contains(child.entity) || stage.world.is_parked(child.entity)
                    })
                    .map(|child| id(Some(child.node)))
                    .collect::<Array>(),
            ),
            "vx" | "vy" | "vz" => {
                let axis = usize::from(key.as_bytes()[1] - b'x');
                Dynamic::from(body().map_or(0.0, |body| body.velocity[axis]))
            }
            "velocity" => vec(body().map_or(Vec3::ZERO, |body| body.velocity.into())),
            "angular_velocity" => vec(body()
                .and_then(|body| body.angular)
                .map_or(Vec3::ZERO, |angular| {
                    Vec3::from_array(angular.velocity) * (180.0 / std::f32::consts::PI)
                })),
            "has_body" => Dynamic::from(body().is_some()),
            "dynamic" => Dynamic::from(body().is_some_and(|body| body.inverse_mass > 0.0)),
            "kinematic" => of_body(|body| Dynamic::from(body.inverse_mass == 0.0)),
            "mass" => maybe(body().map(|body| {
                Dynamic::from(if body.inverse_mass > 0.0 {
                    1.0 / body.inverse_mass
                } else {
                    object.mass
                })
            })),
            "gravity_scale" => of_body(|body| Dynamic::from(body.gravity_scale)),
            "damping" => of_body(|body| Dynamic::from(body.damping)),
            "angular_damping" => of_body(|body| Dynamic::from(body.angular_damping)),
            "friction" => of_body(|body| Dynamic::from(body.friction)),
            "bounciness" => of_body(|body| Dynamic::from(body.restitution)),
            "trigger" => of_body(|body| Dynamic::from(body.trigger)),
            "layers" => of_body(|body| Dynamic::from(INT::from(body.collision.layers))),
            "freeze_rotation" => of_body(|body| {
                Dynamic::from(
                    body.angular.is_none()
                        || body.locks & axiom_physics::lock::ALL_ROTATION
                            == axiom_physics::lock::ALL_ROTATION,
                )
            }),
            "visible" => Dynamic::from(!look.is_some_and(|look| look.hidden)),
            "typing" => {
                let ui = stage.ui.as_deref();
                let field = ui.is_some_and(|ui| ui.input_fields.contains_key(&node));
                maybe(field.then(|| Dynamic::from(stage.widgets.focused == Some(node))))
            }
            "shader_values" => array(&look.map_or([0.0; 4], |look| look.values)),
            "mesh" => maybe(stage.runtime_meshes.get(&node).cloned().map(Dynamic::from)),
            "model" => maybe(
                look.and_then(|look| look.model.clone())
                    .or_else(|| stage.objects[index].asset.as_deref().map(Arc::from))
                    .map(|path| Dynamic::from(ImmutableString::from(&*path))),
            ),
            "material" => maybe(
                look.and_then(|look| look.material.clone())
                    .map(|path| Dynamic::from(ImmutableString::from(&*path))),
            ),
            "clip" => maybe(
                look.and_then(|look| look.audio.as_ref()?.clip.clone())
                    .map(|path| Dynamic::from(ImmutableString::from(&*path))),
            ),
            "collider_mesh" => maybe(
                stage
                    .mesh_colliders
                    .get(&node)
                    .map(|feed| Dynamic::from(feed.mesh.clone())),
            ),
            "collider_ready" => Dynamic::from(
                stage
                    .mesh_colliders
                    .get(&node)
                    .is_none_or(|feed| !feed.waits()),
            ),
            "color" if crate::script_ui::draws(stage.ui.as_deref(), node) => {
                crate::script_ui::get(stage.ui.as_deref(), node, key)
            }
            "alpha" if !crate::script_ui::fades(stage.ui.as_deref(), node) => {
                Dynamic::from(look.and_then(|look| look.opacity).unwrap_or(1.0))
            }
            _ if crate::script_ui::UI_KEYS.contains(&key) => {
                crate::script_ui::get(stage.ui.as_deref(), node, key)
            }
            "emission" => maybe(look.and_then(|look| look.glow).map(rgb)),
            "color" => rgb(look.and_then(|look| look.color).unwrap_or([1.0; 3])),
            "light_on" | "light_color" | "light_intensity" | "light_range" | "light_angle" => {
                maybe(look.and_then(|look| look.light).map(|light| match key {
                    "light_on" => Dynamic::from(light.on),
                    "light_color" => rgb(light.color),
                    "light_intensity" => Dynamic::from(light.intensity),
                    "light_range" => Dynamic::from(light.range),
                    _ => Dynamic::from(light.spot_angle),
                }))
            }
            "fov" => maybe(
                look.and_then(|look| look.camera)
                    .map(|camera| Dynamic::from(camera.fov)),
            ),
            "sound_group" => maybe(
                look.and_then(|look| look.audio.as_ref())
                    .map(|audio| Dynamic::from(ImmutableString::from(&*audio.group))),
            ),
            "animation" => maybe(stage.animators.status_of(node).map(|status| {
                let clip = status.clip.map_or(Dynamic::UNIT, Dynamic::from);
                let entries = [
                    ("clip", clip),
                    ("state", status.state.map_or(Dynamic::UNIT, Dynamic::from)),
                    ("time", Dynamic::from(status.time)),
                    ("duration", Dynamic::from(status.duration)),
                    ("playing", Dynamic::from(status.playing)),
                    ("fading", Dynamic::from(status.fading)),
                ];
                let entries = entries.into_iter().map(|(key, value)| (key.into(), value));
                Dynamic::from(entries.collect::<rhai::Map>())
            })),
            "animation_speed" => maybe(stage.animators.speed(node).map(Dynamic::from)),
            "front_fov" => maybe(
                look.and_then(|look| look.camera?.front_fov)
                    .map(Dynamic::from),
            ),
            "ortho_size" => maybe(
                look.and_then(|look| look.camera?.orthographic)
                    .map(Dynamic::from),
            ),
            "near" => maybe(
                look.and_then(|look| look.camera)
                    .map(|camera| Dynamic::from(camera.near)),
            ),
            "far" => maybe(
                look.and_then(|look| look.camera)
                    .map(|camera| Dynamic::from(camera.far)),
            ),
            "in_front" => maybe(
                look.map(|look| Dynamic::from(look.front))
                    .or(Some(false.into())),
            ),
            "background" => maybe(look.and_then(|look| look.camera?.background).map(rgb)),
            "volume" => maybe(
                look.and_then(|look| look.audio.as_ref())
                    .map(|audio| Dynamic::from(audio.volume)),
            ),
            "pitch" => maybe(
                look.and_then(|look| look.audio.as_ref())
                    .map(|audio| Dynamic::from(audio.pitch)),
            ),
            "text" => maybe(
                stage
                    .ui
                    .as_ref()
                    .filter(|ui| ui.texts.contains_key(&node))
                    .and_then(|ui| stage.widgets.text_of(ui, node))
                    .or_else(|| stage.texts.get(&node).cloned())
                    .map(|text| Dynamic::from(ImmutableString::from(text))),
            ),
            "value" => {
                use crate::ui_widgets::WidgetValue;
                match stage
                    .ui
                    .as_ref()
                    .and_then(|ui| stage.widgets.value(ui, node))
                {
                    Some(WidgetValue::Flag(on)) => Dynamic::from(on),
                    Some(WidgetValue::Number(number)) => Dynamic::from(number as FLOAT),
                    Some(WidgetValue::Text(text)) => Dynamic::from(ImmutableString::from(text)),
                    Some(WidgetValue::None) | None => Dynamic::UNIT,
                }
            }
            "destination" | "remaining_distance" | "has_path" | "on_link" | "on_navmesh"
            | "agent_speed" => maybe(
                stage
                    .navigation
                    .as_ref()
                    .and_then(|navigation| navigation.status(node))
                    .map(|status| match key {
                        "destination" => status.destination.map_or(Dynamic::UNIT, vec),
                        "remaining_distance" => Dynamic::from(status.remaining_distance as FLOAT),
                        "has_path" => Dynamic::from(status.has_path),
                        "on_link" => Dynamic::from(status.on_link),
                        "on_navmesh" => Dynamic::from(status.on_navmesh),
                        _ => Dynamic::from(status.velocity.length() as FLOAT),
                    }),
            ),
            "is_grounded"
            | "controller_velocity"
            | "rpm"
            | "wheel_grounded"
            | "motor_torque"
            | "brake_torque"
            | "steer_angle" => maybe(
                stage
                    .physics
                    .as_ref()
                    .and_then(|physics| physics.status(node))
                    .and_then(|status| {
                        Some(match key {
                            "is_grounded" => {
                                Dynamic::from(status.controller.then_some(status.grounded)?)
                            }
                            "controller_velocity" => {
                                vec(status.controller.then_some(status.velocity)?)
                            }
                            "rpm" => Dynamic::from(status.wheel.then_some(status.rpm)?),
                            "wheel_grounded" => {
                                Dynamic::from(status.wheel.then_some(status.wheel_grounded)?)
                            }
                            "motor_torque" => Dynamic::from(status.motor_torque),
                            "brake_torque" => Dynamic::from(status.brake_torque),
                            _ => Dynamic::from(status.steer_angle),
                        })
                    }),
            ),
            "controller_snap" => maybe(
                stage
                    .physics
                    .as_ref()
                    .and_then(|physics| physics.controller_snap(node))
                    .map(Dynamic::from),
            ),
            "controller_height" => maybe(
                stage
                    .controller_shape(index)
                    .map(|(height, _)| Dynamic::from(height)),
            ),
            "controller_center" => {
                maybe(stage.controller_shape(index).map(|(_, center)| vec(center)))
            }
            "video_time" | "video_length" | "video_playing" | "timeline_time"
            | "timeline_length" | "timeline_playing" => {
                let media = stage.media.as_ref();
                let clock = if key.starts_with("video") {
                    media.and_then(|media| media.video(node))
                } else {
                    media.and_then(|media| media.director(node))
                };
                maybe(clock.map(|clock| match key.rsplit('_').next() {
                    Some("time") => Dynamic::from(clock.time as FLOAT),
                    Some("length") => Dynamic::from(clock.length as FLOAT),
                    _ => Dynamic::from(clock.playing),
                }))
            }
            _ => return None,
        })
    }

    /// Write a property of an object; false for an unknown name.
    pub fn object_set(&mut self, index: usize, key: &str, value: &Dynamic) -> Outcome<bool> {
        let node = self.node(index);
        // `ctx.position.to_string()` writes the unchanged value back.
        if OBJECT_KEYS.contains(&key)
            && self
                .object_get(index, key)
                .is_some_and(|now| same(&now, value))
        {
            return Ok(true);
        }
        match key {
            "x" | "y" | "z" => {
                let mut position = self.stage.world_of(index).w_axis.truncate();
                position[usize::from(key.as_bytes()[0] - b'x')] = want_number(key, value)?;
                self.set_position(index, position)?;
            }
            "position" => {
                let to = self.point(key, value)?;
                self.set_position(index, to)?;
            }
            "rotation" | "orientation" => {
                let turn = want(
                    key,
                    "angles vec3(x, y, z) or a quat",
                    value,
                    rotation(value),
                )?;
                self.set_rotation(index, turn)?;
            }
            "scale" => {
                let scale = number(value).map(Vec3::splat).or_else(|| vector(value));
                self.set_scale(index, want(key, "vec3 or a number", value, scale)?)?;
            }
            "yaw" => {
                let yaw = want_number(key, value)?;
                self.set_yaw(index, yaw)?;
            }
            "local_position" | "local_rotation" | "local_scale" => {
                let (mut scale, mut turn, mut position) =
                    self.stage.local_of(index).to_scale_rotation_translation();
                match key {
                    "local_position" => position = want_vector(key, value)?,
                    "local_rotation" => {
                        turn = want(
                            key,
                            "angles vec3(x, y, z) or a quat",
                            value,
                            rotation(value),
                        )?
                    }
                    _ => {
                        let next = number(value).map(Vec3::splat).or_else(|| vector(value));
                        scale = want(key, "vec3 or a number", value, next)?;
                    }
                }
                let parent = self.stage.objects[index].parent;
                if key == "local_scale" {
                    let by = parent.map_or(Vec3::ONE, |parent| {
                        self.stage
                            .world_of(parent)
                            .to_scale_rotation_translation()
                            .0
                    });
                    self.set_scale(index, scale * by)?;
                } else {
                    let local = Mat4::from_scale_rotation_translation(scale, turn, position);
                    let world = parent.map_or(local, |parent| self.stage.world_of(parent) * local);
                    told(self.stage.set_world(index, world))?;
                }
            }
            "forward" => {
                let direction = want_vector(key, value)?;
                let from = self.stage.world_of(index).w_axis.truncate();
                self.look_at(index, from + direction)?;
            }
            "name" | "tag" => {
                let text = want(key, "text", value, value.clone().into_string().ok())?;
                if text.chars().count() > 128 {
                    return fail(format!("{key} is longer than 128 characters"));
                }
                let object = &mut self.stage.objects[index];
                if key == "name" {
                    object.name = text;
                    self.stage.family += 1;
                } else {
                    object.tag = text;
                }
            }
            "smooth" => {
                if want_flag(key, value)? {
                    self.stage.smooth.rough.remove(&node);
                } else {
                    self.stage.smooth.rough.insert(node);
                }
            }
            "active" => {
                let active = want_flag(key, value)?;
                let owed = self.set_active(index, active)?;
                self.owed.extend(owed);
            }
            "parent" => {
                let parent = if value.is_unit() {
                    None
                } else {
                    match want(
                        key,
                        "an object id, or -1 for none",
                        value,
                        value.as_int().ok(),
                    )? {
                        -1 => None,
                        parent => Some(self.at(parent)?),
                    }
                };
                let (entered, left) = told(self.stage.set_parent(index, parent))?;
                let owed = self.switched(&entered, &left);
                self.owed.extend(owed);
            }
            "vx" | "vy" | "vz" => {
                let speed = want_number(key, value)?;
                let axis = usize::from(key.as_bytes()[1] - b'x');
                if self.stage.body(index).is_none() && speed == 0.0 {
                    return Ok(true);
                }
                self.need_body(index, "velocity")?;
                if self.moved_by_script(index, key, speed != 0.0) {
                    return Ok(true);
                }
                told(
                    self.stage
                        .edit_body(index, |body| body.velocity[axis] = speed),
                )?;
            }
            "velocity" => {
                let speed = want_vector(key, value)?;
                self.need_body(index, key)?;
                if self.moved_by_script(index, key, speed != Vec3::ZERO) {
                    return Ok(true);
                }
                told(
                    self.stage
                        .edit_body(index, |body| body.velocity = speed.to_array()),
                )?;
            }
            "controller_snap" => {
                let found = number(value).filter(|distance| (0.0..=10.0).contains(distance));
                let distance = want(key, "0…10 metres", value, found)?;
                let node = self.node(index);
                let physics = self.stage.physics.as_mut();
                if !physics.is_some_and(|physics| physics.set_controller_snap(node, distance)) {
                    return fail(format!("{key} needs a Character Controller"));
                }
            }
            "controller_height" | "controller_center" => {
                let Some(shape) = self.stage.controller_shape(index) else {
                    return fail(format!("{key} needs a Character Controller"));
                };
                let shape = match key {
                    "controller_height" => {
                        let height = want_number(key, value)?;
                        crate::stage::on_its_feet(shape, height)
                    }
                    _ => (shape.0, want_vector(key, value)?),
                };
                told(self.stage.reshape_controller(index, shape))?;
            }
            "angular_velocity" => {
                let speed = want_vector(key, value)?;
                self.need_body(index, key)?;
                if self.moved_by_script(index, key, speed != Vec3::ZERO) {
                    return Ok(true);
                }
                self.stage.objects[index].rotates = true;
                let frozen = std::mem::take(&mut self.stage.objects[index].frozen);
                told(self.stage.edit_body(index, |body| {
                    if frozen {
                        body.locks &= !axiom_physics::lock::ALL_ROTATION;
                    }
                    let mut angular = body.angular.unwrap_or_default();
                    angular.velocity = (speed * (std::f32::consts::PI / 180.0)).to_array();
                    body.angular = Some(angular);
                }))?;
            }
            "kinematic" => {
                let kinematic = want_flag(key, value)?;
                self.need_body(index, key)?;
                let mass = self.stage.objects[index].mass;
                let rotates = self.stage.objects[index].rotates;
                let held = self
                    .stage
                    .body(index)
                    .is_some_and(|body| body.inverse_mass == 0.0);
                if held != kinematic {
                    self.stage.settle(index);
                }
                told(self.stage.edit_body(index, |body| {
                    // A collider without a Rigidbody stays what it is.
                    body.kinematic = kinematic && (body.kinematic || body.inverse_mass > 0.0);
                    if kinematic {
                        body.inverse_mass = 0.0;
                        body.velocity = [0.0; 3];
                        if let Some(angular) = &mut body.angular {
                            angular.velocity = [0.0; 3];
                        }
                    } else if body.inverse_mass == 0.0 {
                        body.inverse_mass = 1.0 / mass;
                        if rotates && body.shape != axiom_physics::ColliderShape::Mesh {
                            body.angular.get_or_insert_with(Default::default);
                        }
                    }
                }))?;
            }
            "mass" => {
                let mass = want_number(key, value)?;
                if !(0.01..=1000.0).contains(&mass) {
                    return fail("mass is 0.01…1000");
                }
                self.need_body(index, key)?;
                self.stage.objects[index].mass = mass;
                told(self.stage.edit_body(index, |body| {
                    if body.inverse_mass > 0.0 {
                        body.inverse_mass = 1.0 / mass;
                    }
                }))?;
            }
            "gravity_scale" | "damping" | "angular_damping" | "friction" | "bounciness" => {
                let number = want_number(key, value)?;
                self.need_body(index, key)?;
                told(self.stage.edit_body(index, |body| {
                    *match key {
                        "gravity_scale" => &mut body.gravity_scale,
                        "damping" => &mut body.damping,
                        "angular_damping" => &mut body.angular_damping,
                        "friction" => &mut body.friction,
                        _ => &mut body.restitution,
                    } = number;
                }))?;
            }
            "trigger" => {
                let trigger = want_flag(key, value)?;
                self.need_body(index, key)?;
                told(self.stage.edit_body(index, |body| body.trigger = trigger))?;
            }
            "layers" => {
                let layers = value.as_int().ok().and_then(|v| u32::try_from(v).ok());
                let layers = want(key, "a layer mask", value, layers)?;
                self.need_body(index, key)?;
                told(
                    self.stage
                        .edit_body(index, |body| body.collision.layers = layers),
                )?;
            }
            "freeze_rotation" => {
                let freeze = want_flag(key, value)?;
                self.need_body(index, key)?;
                self.stage.objects[index].frozen = false;
                self.stage.objects[index].rotates = !freeze;
                told(self.stage.edit_body(index, |body| {
                    if freeze {
                        body.locks |= axiom_physics::lock::ALL_ROTATION;
                        if let Some(angular) = &mut body.angular {
                            angular.velocity = [0.0; 3];
                        }
                    } else {
                        body.locks &= !axiom_physics::lock::ALL_ROTATION;
                        body.angular.get_or_insert_with(Default::default);
                    }
                }))?;
            }
            "typing" => {
                let on = want_flag(key, value)?;
                let Stage { ui, widgets, .. } = &mut self.stage;
                let fields = ui.as_ref().filter(|ui| ui.input_fields.contains_key(&node));
                let Some(ui) = fields else {
                    return fail("typing: the object has no Input Field");
                };
                if on && widgets.focused != Some(node) {
                    // The field before it is done, as with a click.
                    widgets.end_edit(ui);
                    widgets.focus(ui, node);
                } else if !on && widgets.focused == Some(node) {
                    widgets.focused = None;
                }
            }
            "shader_values" => {
                let list = value.read_lock::<Array>();
                let list = list.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                let mut values = [0.0; 4];
                if list.is_empty() || list.len() > 4 {
                    return fail("shader_values must be a list of 1 to 4 numbers");
                }
                for (own, item) in values.iter_mut().zip(list) {
                    *own = want_number(key, item)?;
                }
                self.stage.looks.entry(node).or_default().values = values;
            }
            "visible" => {
                let visible = want_flag(key, value)?;
                self.stage.looks.entry(node).or_default().hidden = !visible;
            }
            "animation_speed" => {
                let speed = crate::script_animation::speed(key, value)?;
                let set = self.stage.animators.set_speed(node, speed);
                set.or_else(|error| fail(error.0))?;
            }
            "in_front" => {
                let front = want_flag(key, value)?;
                self.stage.looks.entry(node).or_default().front = front;
            }
            "mesh" | "collider_mesh" => {
                let mesh = value.read_lock::<MeshRef>().map(|mesh| mesh.clone());
                if mesh.is_none() && !value.is_unit() {
                    want(
                        key,
                        "a mesh of ctx.create_mesh, or () for none",
                        value,
                        None::<()>,
                    )?;
                }
                match (key, mesh) {
                    ("mesh", Some(mesh)) if mesh.data().is_none() => {
                        return fail("the mesh was freed")
                    }
                    ("mesh", Some(mesh)) => {
                        self.stage.runtime_meshes.insert(node, mesh);
                    }
                    ("mesh", None) => {
                        self.stage.runtime_meshes.remove(&node);
                    }
                    (_, mesh) => told(self.stage.set_collider_mesh(index, mesh))?,
                }
            }
            "color" if crate::script_ui::draws(self.stage.ui.as_deref(), node) => {
                self.ui_set(node, key, value)?
            }
            "alpha" if !crate::script_ui::fades(self.stage.ui.as_deref(), node) => {
                let alpha = want_number(key, value)?;
                if !(0.0..=1.0).contains(&alpha) {
                    return fail("alpha is out of range");
                }
                self.stage.looks.entry(node).or_default().opacity = Some(alpha);
            }
            _ if crate::script_ui::UI_KEYS.contains(&key) => self.ui_set(node, key, value)?,
            "emission" => {
                let glow = match value.is_unit() {
                    true => None,
                    false => Some(want_color(key, value)?),
                };
                self.stage.looks.entry(node).or_default().glow = glow;
            }
            "color" => {
                let color = want_color(key, value)?;
                self.stage.looks.entry(node).or_default().color = Some(color);
            }
            "light_on" | "light_color" | "light_intensity" | "light_range" | "light_angle" => {
                let Some(light) = self
                    .stage
                    .looks
                    .get_mut(&node)
                    .and_then(|look| look.light.as_mut())
                else {
                    return fail(format!("{key}: the object has no light"));
                };
                match key {
                    "light_on" => light.on = want_flag(key, value)?,
                    "light_color" => {
                        light.color = want_color(key, value)?.map(|part| part.min(1.0))
                    }
                    "light_intensity" => {
                        light.intensity = want_number(key, value)?.clamp(0.0, 128.0)
                    }
                    "light_range" => light.range = want_number(key, value)?.clamp(0.1, 1000.0),
                    _ => light.spot_angle = want_number(key, value)?.clamp(4.0, 178.0),
                }
            }
            "fov" | "front_fov" | "background" | "ortho_size" | "near" | "far" => {
                let Some(camera) = self
                    .stage
                    .looks
                    .get_mut(&node)
                    .and_then(|look| look.camera.as_mut())
                else {
                    return fail(format!("{key}: the object has no camera"));
                };
                if key == "ortho_size" {
                    camera.orthographic = match value.is_unit() {
                        true => None,
                        false => Some(want_number(key, value)?.clamp(0.001, 1e5)),
                    };
                } else if key == "near" {
                    // Never beyond the other one.
                    let most = (camera.far * 0.5).min(1000.0);
                    camera.near = want_number(key, value)?.clamp(0.001, most.max(0.001));
                } else if key == "far" {
                    let least = (camera.near * 2.0).max(0.1);
                    camera.far = want_number(key, value)?.clamp(least, 1e5);
                } else if key == "fov" {
                    camera.fov = want_number(key, value)?.clamp(1.0, 179.0);
                } else if key == "front_fov" {
                    camera.front_fov = if value.is_unit() {
                        None
                    } else {
                        Some(want_number(key, value)?.clamp(1.0, 179.0))
                    };
                } else {
                    camera.background = if value.is_unit() {
                        None
                    } else {
                        Some(want_color(key, value)?)
                    };
                }
            }
            "volume" | "pitch" | "sound_group" => {
                let Some(audio) = self
                    .stage
                    .looks
                    .get_mut(&node)
                    .and_then(|look| look.audio.as_mut())
                else {
                    return fail(format!("{key}: the object has no Audio Source"));
                };
                if key == "sound_group" {
                    let name = value.clone().into_string().ok();
                    let name = name.filter(|name| crate::app::valid_group(name));
                    audio.group = want(key, "the name of a group of sounds", value, name)?.into();
                } else if key == "volume" {
                    audio.volume = want_number(key, value)?.clamp(0.0, 1.0);
                } else {
                    audio.pitch = want_number(key, value)?.clamp(0.1, 3.0);
                }
            }
            "model" | "material" => {
                let path = file(key, value)?;
                let look = self.stage.looks.entry(node).or_default();
                *match key {
                    "model" => &mut look.model,
                    _ => &mut look.material,
                } = path;
            }
            "clip" => {
                let path = file(key, value)?;
                let looks = &mut self.stage.looks;
                let Some(audio) = looks.get_mut(&node).and_then(|look| look.audio.as_mut()) else {
                    return fail(format!("{key}: the object has no Audio Source"));
                };
                audio.clip = path;
            }
            "text" | "value" => self.set_widget(node, key, value)?,
            "destination" => {
                let point = if value.is_unit() {
                    None
                } else {
                    Some(self.point("destination", value)?)
                };
                let Some(navigation) = &mut self.stage.navigation else {
                    return Ok(true);
                };
                let now = navigation.status(node).map(|status| status.destination);
                if now.is_some_and(|now| now != point) {
                    navigation.set_destination(node, point);
                }
            }
            "motor_torque" | "brake_torque" | "steer_angle" => {
                let number = want_number(key, value)?;
                if number.abs() > 1e7 {
                    return fail(format!("{key} is out of range"));
                }
                if let Some(physics) = &mut self.stage.physics {
                    physics.request(
                        node,
                        match key {
                            "motor_torque" => PhysicsRequest::Motor(number),
                            "brake_torque" => PhysicsRequest::Brake(number),
                            _ => PhysicsRequest::Steer(number),
                        },
                    );
                }
            }
            _ if REQUEST_KEYS.contains(&key) => self.request(index, key, value)?,
            _ if OBJECT_KEYS.contains(&key) => read_only(key, value, None)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Whether a speed (`given`: any but none) is of no use to a body that
    /// physics does not move; told once for each object.
    fn moved_by_script(&mut self, index: usize, key: &str, given: bool) -> bool {
        let body = self.stage.body(index);
        let still = body.is_some_and(|body| body.inverse_mass == 0.0);
        let node = self.node(index);
        if still && given && self.speeds_refused.insert(node) {
            let name = self.stage.objects[index].name.clone();
            let text = format!(
                "{key} does nothing: object {name} is kinematic or has no Rigidbody, so physics does not move it. Move it with position, or set kinematic = false"
            );
            self.log
                .push_as(crate::behaviors::LogKind::Warning, None, &text);
        }
        still
    }

    fn need_body(&self, index: usize, key: &str) -> Outcome<()> {
        if self.stage.body(index).is_some() || !self.stage.alive(index) {
            return Ok(());
        }
        fail(format!("{key} needs a Rigidbody or a collider"))
    }

    fn set_widget(&mut self, node: u32, key: &str, value: &Dynamic) -> Outcome<()> {
        use crate::ui_widgets::WidgetValue;
        let words = || {
            value
                .clone()
                .into_string()
                .unwrap_or_else(|_| value.to_string())
        };
        let in_canvas = |ui: &crate::ui::UiComponents| ui.texts.contains_key(&node);
        if key == "text" && !self.stage.ui.as_deref().is_some_and(in_canvas) {
            // A Text Mesh.
            if let Some(text) = self.stage.texts.get_mut(&node) {
                *text = words();
                text.truncate(text.floor_char_boundary(crate::effects::MAX_TEXT_MESH_LENGTH));
            }
            return Ok(());
        }
        let Some(ui) = &self.stage.ui else {
            return Ok(());
        };
        if key == "text" {
            let text: String = words().chars().take(16_384).collect();
            if self.stage.widgets.text_of(ui, node).as_ref() != Some(&text) {
                self.stage.widgets.texts.insert(node, text);
            }
            return Ok(());
        }
        let Some(before) = self.stage.widgets.value(ui, node) else {
            return Ok(());
        };
        let after = match before {
            WidgetValue::Flag(_) => value.as_bool().ok().map(WidgetValue::Flag),
            WidgetValue::Number(_) => number(value).map(WidgetValue::Number),
            WidgetValue::Text(_) => value.clone().into_string().ok().map(WidgetValue::Text),
            WidgetValue::None => None,
        };
        let Some(after) = after else {
            return fail("value has the wrong type for this control");
        };
        if after != before {
            self.stage.widgets.set_value(ui, node, &after);
        }
        Ok(())
    }

    /// Whether the Animator knows the clip.
    pub fn animate(&mut self, node: u32, action: crate::animators::AnimationAction) -> bool {
        let request = crate::animators::AnimationRequest { node, action };
        let known = self.stage.animators.apply(&request);
        self.stage.refresh_animated();
        known
    }

    /// Tell once that an Animator has no such clip, and which it has.
    pub fn unknown_clip(&mut self, node: u32, clip: &str) {
        let names = self.stage.animators.clip_names(node);
        if !self.stage.animators.moves(node) || !self.unknown_clips.insert((node, clip.to_owned()))
        {
            return;
        }
        let warning = crate::behaviors::LogKind::Warning;
        if let Some(layer) = self.stage.animators.layer_of_state(node, clip) {
            let text = format!(
                "play_animation: the state {clip} is in the layer {layer}: play_animation(\"{clip}\", 0.2, #{{ layer: \"{layer}\" }})"
            );
            self.log.push_as(warning, None, &text);
            return;
        }
        let alike = crate::script_animation::alike(clip, names);
        let have = match alike.is_empty() {
            true => "it has none".to_owned(),
            false => format!("it has {}", alike.join(", ")),
        };
        // With a controller it is states that are played.
        let text = match self.stage.animators.parameters(node) {
            Some(_) => format!("play_animation: the controller has no state {clip}; {have}"),
            None => format!("play_animation: the Animator has no clip {clip}; {have}"),
        };
        self.log.push_as(warning, None, &text);
    }

    /// `ctx.play_animation("Run", 0.2)`: over to a clip within some seconds.
    pub fn cross_fade(&mut self, index: usize, clip: &str, seconds: &Dynamic) -> Outcome<()> {
        use crate::animators::AnimationAction;
        let fade = crate::script_animation::seconds("play_animation", seconds)?;
        let node = self.node(index);
        if !self.animate(node, AnimationAction::CrossFade(clip.to_owned(), fade)) {
            self.play_later(node, crate::animators::Play::new(clip.to_owned(), fade));
        }
        Ok(())
    }

    /// `ctx.play_sound = true` and the like (`false` asks for nothing).
    pub fn request(&mut self, index: usize, key: &str, value: &Dynamic) -> Outcome<()> {
        use crate::animators::AnimationAction;
        use crate::media::MediaRequest;
        let node = self.node(index);
        match key {
            "ui_text" | "ui_show" | "ui_value" => return self.edit_document(node, key, value),
            "emit_particles" => {
                let count = value.as_int().ok().filter(|count| {
                    (0..=INT::from(crate::particles::MAX_PARTICLES)).contains(count)
                });
                let count = want(key, "an integer 0..2000", value, count)?;
                if count > 0 {
                    self.particle(node, ParticleAction::Emit(count as u32));
                }
                return Ok(());
            }
            "play_animation" => {
                let name = value
                    .clone()
                    .into_string()
                    .ok()
                    .filter(|name| name.chars().count() <= 128);
                let name = want(key, "a clip name (text)", value, name)?;
                if !name.is_empty() && !self.animate(node, AnimationAction::Play(name.clone())) {
                    self.play_later(node, crate::animators::Play::new(name, 0.0));
                }
                return Ok(());
            }
            _ => {}
        }
        if !want_flag(key, value)? {
            return Ok(());
        }
        let mut media = |request: MediaRequest| {
            if let Some(media) = &mut self.stage.media {
                media.apply(node, request);
            }
        };
        match key {
            "play_video" => media(MediaRequest::PlayVideo),
            "pause_video" => media(MediaRequest::PauseVideo),
            "stop_video" => media(MediaRequest::StopVideo),
            "play_timeline" => media(MediaRequest::PlayTimeline),
            "pause_timeline" => media(MediaRequest::PauseTimeline),
            "stop_timeline" => media(MediaRequest::StopTimeline),
            "play_particles" => self.particle(node, ParticleAction::Play),
            "stop_particles" => self.particle(node, ParticleAction::Stop),
            "stop_animation" => {
                self.animate(node, AnimationAction::Stop);
            }
            _ => {
                if self.sounds.len() >= MAX_SOUND_REQUESTS {
                    self.sounds.pop_front();
                }
                self.sounds.push_back(SoundRequest {
                    node,
                    play: key == "play_sound",
                });
            }
        }
        Ok(())
    }

    fn particle(&mut self, node: u32, action: ParticleAction) {
        if self.particles.len() >= MAX_SOUND_REQUESTS {
            self.particles.pop_front();
        }
        self.particles.push_back(ParticleRequest { node, action });
    }

    fn edit_document(&mut self, node: u32, key: &str, value: &Dynamic) -> Outcome<()> {
        let Some(media) = &mut self.stage.media else {
            return Ok(());
        };
        if media.document(node).is_none() {
            return Ok(());
        }
        let map = value.clone().try_cast::<Map>();
        let map = want(key, "a map of element names", value, map)?;
        if map.len() > crate::media::MAX_UI_OVERRIDES {
            return fail(format!("{key} has too many elements"));
        }
        let mut edit = crate::media::DocumentEdit::default();
        for (name, value) in &map {
            let field = format!("{key}.{name}");
            let name = name.to_string();
            match key {
                "ui_text" => {
                    let text = value
                        .clone()
                        .into_string()
                        .ok()
                        .or_else(|| {
                            (value.is_int() || value.is_float() || value.is_bool())
                                .then(|| value.to_string())
                        })
                        .map(|text| text.chars().take(1024).collect::<String>());
                    edit.texts.push((name, want(&field, "text", value, text)?));
                }
                "ui_show" => edit.shown.push((name, want_flag(&field, value)?)),
                _ => {
                    let number = number(value)
                        .or_else(|| value.as_bool().ok().map(|on| f32::from(u8::from(on))));
                    let number = want(&field, "a number", value, number)?;
                    edit.values.push((name, number.clamp(-1e9, 1e9)));
                }
            }
        }
        media.edit_document(node, edit);
        Ok(())
    }

    /// Switch an object on or off; returns the lifecycle calls it causes.
    pub fn set_active(
        &mut self,
        index: usize,
        active: bool,
    ) -> Outcome<Vec<(usize, &'static str)>> {
        let (entered, left) = told(self.stage.set_active(index, active))?;
        Ok(self.switched(&entered, &left))
    }

    /// Scripts of objects that left get `on_disable`, those that entered
    /// `awake` (the first time) and `on_enable`.
    pub fn switched(&mut self, entered: &[usize], left: &[usize]) -> Vec<(usize, &'static str)> {
        let nodes =
            |objects: &[usize]| -> Vec<u32> { objects.iter().map(|&at| self.node(at)).collect() };
        let (entered, left) = (nodes(entered), nodes(left));
        let mut calls = Vec::new();
        for (index, script) in self.scripts.iter_mut().enumerate() {
            if left.contains(&script.node) && script.active {
                script.active = false;
                if script.hooks.on_disable {
                    calls.push((index, "on_disable"));
                }
            }
        }
        if !left.is_empty() {
            let scripts = &self.scripts;
            self.timers
                .retain(|timer| !left.contains(&scripts[timer.script].node));
        }
        for (index, script) in self.scripts.iter_mut().enumerate() {
            if !entered.contains(&script.node) || script.destroyed {
                continue;
            }
            if !std::mem::replace(&mut script.awake, true) && script.hooks.awake {
                calls.push((index, "awake"));
            }
            if script.enabled {
                let was = std::mem::replace(&mut script.active, true);
                if !was && script.hooks.on_enable {
                    calls.push((index, "on_enable"));
                }
            }
        }
        calls
    }

    /// Destroy an object when the current phase ends.
    pub fn destroy_later(&mut self, index: usize, after: f32) {
        let node = self.node(index);
        if after > 0.0 {
            self.doomed.push((self.stage.time + f64::from(after), node));
        } else if !self.destroying.contains(&node) {
            self.destroying.push(node);
        }
    }

    /// Push a body: `force`, `impulse`, `velocity` or `acceleration`.
    pub fn push(&mut self, index: usize, force: Vec3, at: Option<Vec3>, mode: &str) -> Outcome<()> {
        let dt = self.stage.dt;
        if self.stage.body(index).is_none() {
            return fail("forces need a Rigidbody");
        }
        if !force.is_finite() || force.abs().max_element() > 1e6 {
            return fail("force is out of range");
        }
        let per_mass = match mode {
            "force" | "impulse" => false,
            "velocity" | "acceleration" => true,
            _ => {
                return fail(format!(
                    "force mode is force, impulse, velocity or acceleration, not {mode}"
                ))
            }
        };
        let scale = if matches!(mode, "force" | "acceleration") {
            dt
        } else {
            1.0
        };
        told(self.stage.edit_body(index, |body| {
            if body.inverse_mass == 0.0 {
                return;
            }
            let impulse = force * scale / if per_mass { body.inverse_mass } else { 1.0 };
            let point = at.unwrap_or(body.centre_of_mass());
            body.apply_impulse_at(impulse, point);
        }))
    }

    pub fn twist(&mut self, index: usize, torque: Vec3, impulse: bool) -> Outcome<()> {
        let dt = if impulse { 1.0 } else { self.stage.dt };
        if self.stage.body(index).is_none() {
            return fail("torque needs a Rigidbody");
        }
        told(self.stage.edit_body(index, |body| {
            if body.inverse_mass > 0.0 {
                crate::physics_runtime::turn(body, torque * dt);
            }
        }))
    }

    /// Fields shared by the queries: `#{ ignore: id, layers: mask,
    /// triggers: false }`. A script's own object is left out.
    pub(crate) fn filter(
        &self,
        own: Option<u32>,
        options: Option<&Map>,
    ) -> Outcome<queries::Filter> {
        let mut filter = queries::Filter {
            exclude: own.and_then(|node| self.stage.entities.get(&node).copied()),
            ..Default::default()
        };
        for (key, value) in options.into_iter().flatten() {
            match key.as_str() {
                "ignore" => {
                    let node = want(key, "an object id", value, value.as_int().ok())?;
                    filter.exclude = self
                        .stage
                        .node_of(node)
                        .and_then(|node| self.stage.entities.get(&node).copied());
                }
                "layers" => {
                    let layers = value.as_int().ok().and_then(|v| u32::try_from(v).ok());
                    filter.layers = want(key, "a layer mask", value, layers)?;
                }
                "triggers" => filter.solid_only = !want_flag(key, value)?,
                _ => {
                    return fail(format!(
                        "query options are ignore, layers and triggers, not {key}"
                    ))
                }
            }
        }
        Ok(filter)
    }

    fn hit(&self, hit: &queries::Hit) -> Dynamic {
        let point = |v: [f64; 3]| vec(Vec3::from_array(v.map(|v| v as f32)));
        let mut map = Map::new();
        map.insert("id".into(), id(&self.stage, self.stage.owner_of(hit.id)));
        map.insert("distance".into(), Dynamic::from(hit.distance as FLOAT));
        map.insert("point".into(), point(hit.position));
        map.insert("normal".into(), point(hit.normal));
        Dynamic::from(map)
    }

    fn ray(
        &self,
        own: Option<u32>,
        origin: Vec3,
        direction: Vec3,
        distance: f32,
        options: Option<&Map>,
    ) -> Outcome<Option<queries::Ray>> {
        if direction.length_squared() < 1e-12 || distance <= 0.0 {
            return Ok(None);
        }
        Ok(Some(queries::Ray {
            origin: origin.to_array(),
            direction: direction.normalize().to_array(),
            distance: distance.clamp(0.001, queries::MAX_DISTANCE),
            filter: queries::Filter {
                skip_inside: true,
                ..self.filter(own, options)?
            },
        }))
    }

    pub fn raycast(
        &self,
        own: Option<u32>,
        origin: Vec3,
        direction: Vec3,
        distance: f32,
        options: Option<&Map>,
    ) -> Outcome<Dynamic> {
        let Some(ray) = self.ray(own, origin, direction, distance, options)? else {
            return Ok(Dynamic::UNIT);
        };
        let hit = told(queries::raycast(&self.stage.world, ray))?;
        Ok(hit.map_or(Dynamic::UNIT, |hit| self.hit(&hit)))
    }

    pub fn raycast_all(
        &self,
        own: Option<u32>,
        origin: Vec3,
        direction: Vec3,
        distance: f32,
        options: Option<&Map>,
    ) -> Outcome<Array> {
        let Some(ray) = self.ray(own, origin, direction, distance, options)? else {
            return Ok(Array::new());
        };
        let hits = told(queries::raycast_all(&self.stage.world, ray))?;
        Ok(hits.iter().map(|hit| self.hit(hit)).collect())
    }

    pub fn sphere_cast(
        &self,
        own: Option<u32>,
        origin: Vec3,
        radius: f32,
        direction: Vec3,
        distance: f32,
        options: Option<&Map>,
    ) -> Outcome<Dynamic> {
        let Some(ray) = self.ray(own, origin, direction, distance, options)? else {
            return Ok(Dynamic::UNIT);
        };
        let hit = told(queries::sphere_cast(
            &self.stage.world,
            queries::SphereCast {
                origin: ray.origin,
                direction: ray.direction,
                distance: ray.distance,
                radius: radius.clamp(0.005, 500.0),
                // What the ball touches already counts.
                filter: queries::Filter {
                    skip_inside: false,
                    ..ray.filter
                },
            },
        ))?;
        Ok(hit.map_or(Dynamic::UNIT, |hit| self.hit(&hit)))
    }

    /// Objects whose colliders touch a sphere.
    pub fn overlap_sphere(
        &self,
        own: Option<u32>,
        center: Vec3,
        radius: f32,
        options: Option<&Map>,
    ) -> Outcome<Array> {
        let found = told(queries::overlap_sphere(
            &self.stage.world,
            queries::SphereOverlap {
                center: center.to_array(),
                radius: radius.clamp(0.005, 500.0),
                limit: queries::MAX_OVERLAP_RESULTS,
                filter: self.filter(own, options)?,
            },
        ))?;
        let mut nodes: Vec<u32> = found
            .ids
            .iter()
            .filter_map(|entity| self.stage.owner_of(*entity))
            .collect();
        nodes.sort_unstable();
        nodes.dedup();
        Ok(nodes
            .into_iter()
            .map(|node| id(&self.stage, Some(node)))
            .collect())
    }

    /// Where two objects touch: point, normal (out of `other`), depth and
    /// the speed they meet at.
    pub fn contact(&self, own: u32, other: INT) -> Dynamic {
        let Some((a, b)) = self.stage.live(own).zip(
            self.stage
                .node_of(other)
                .and_then(|node| self.stage.live(node)),
        ) else {
            return Dynamic::UNIT;
        };
        let entities = (self.stage.objects[a].entity, self.stage.objects[b].entity);
        let Some(contact) =
            axiom_physics::contacts::contact_point(&self.stage.world, entities.0, entities.1)
        else {
            return Dynamic::UNIT;
        };
        let speed = |index: usize| {
            let entity = &self.stage.objects[index].entity;
            let speed = self.stage.approach.get(entity);
            speed.copied().unwrap_or(Vec3::ZERO)
        };
        let mut map = Map::new();
        map.insert("id".into(), Dynamic::from(other));
        map.insert("point".into(), vec(contact.point.into()));
        map.insert("normal".into(), vec(contact.normal.into()));
        map.insert("depth".into(), Dynamic::from(contact.depth));
        map.insert("velocity".into(), vec(speed(a) - speed(b)));
        Dynamic::from(map)
    }

    /// A script-level property (`ctx.dt`, `ctx.state`…); None: unknown.
    pub fn ctx_get(&self, script: usize, key: &str) -> Option<Dynamic> {
        let instance = &self.scripts[script];
        let stage = &self.stage;
        let frame = &self.frame;
        let devices = &stage.devices;
        let lists = || frame.contacts.get(&instance.node);
        let ids = |list: Option<&Vec<(INT, bool)>>| {
            Dynamic::from(
                list.into_iter()
                    .flatten()
                    .map(|(other, _)| Dynamic::from(*other))
                    .collect::<Array>(),
            )
        };
        let player = || stage.players.player(instance.node);
        Some(match key {
            "state" => Dynamic::from(instance.state.clone()),
            "fields" => Dynamic::from(instance.fields.clone()),
            "globals" => Dynamic::from(self.globals.clone()),
            "enabled" => Dynamic::from(instance.enabled),
            "slot" => Dynamic::from(instance.slot as INT),
            "dt" => Dynamic::from(stage.dt),
            "time" => Dynamic::from(stage.time as FLOAT),
            "real_time" => Dynamic::from((stage.frame as f64 * crate::FIXED_DT) as FLOAT),
            "frame" => Dynamic::from(stage.frame as INT),
            "time_scale" => Dynamic::from(stage.time_scale),
            "game_values" => array(&stage.game_values),
            "fog" => crate::script_math::fog_map(&stage.fog),
            "net" => self.net_state(),
            "memory_used" => Dynamic::from(self.memory.used() as INT),
            "memory_limit" => Dynamic::from(self.memory.limit() as INT),
            "typed" => Dynamic::from(ImmutableString::from(devices.typed.as_str())),
            "loading_scene" => self
                .loading
                .as_ref()
                .map_or(Dynamic::UNIT, |name| Dynamic::from(name.clone())),
            _ if crate::app::APP_KEYS.contains(&key) => {
                stage.app.get(key, stage.frame as f64 * crate::FIXED_DT)
            }
            "listening" => {
                let bindings = stage.bindings.as_ref();
                Dynamic::from(bindings.is_some_and(|bindings| bindings.is_listening()))
            }
            "actions" => {
                let bindings = stage.bindings.iter();
                let names = bindings.flat_map(|bindings| bindings.actions());
                let names: rhai::Array = names.map(|name| Dynamic::from(name.to_owned())).collect();
                Dynamic::from(names)
            }
            "input_x" => Dynamic::from(frame.input.x),
            "input_z" => Dynamic::from(frame.input.y),
            "input" | "pressed" | "released" => {
                // A Player Input object reads its own device.
                if let (Some(_), Some(actions)) = (player(), &frame.actions) {
                    let state = stage.players.input_for(instance.node, actions).flatten();
                    let (values, pressed, released) =
                        crate::behaviors::action_maps(state, actions, frame.between_ticks);
                    return Some(Dynamic::from(match key {
                        "input" => values,
                        "pressed" => pressed,
                        _ => released,
                    }));
                }
                Dynamic::from(match key {
                    "input" => frame.values.clone(),
                    "pressed" => frame.pressed.clone(),
                    _ => frame.released.clone(),
                })
            }
            "mouse" => vec(Vec3::new(
                devices.pointer.position[0],
                devices.pointer.position[1],
                0.0,
            )),
            "mouse_x" => Dynamic::from(devices.pointer.position[0]),
            "mouse_y" => Dynamic::from(devices.pointer.position[1]),
            "mouse_dx" => Dynamic::from(devices.motion[0]),
            "mouse_dy" => Dynamic::from(devices.motion[1]),
            "scroll" => Dynamic::from(devices.scroll),
            "cursor_visible" => Dynamic::from(stage.cursor.visible),
            "cursor_locked" => Dynamic::from(stage.cursor.locked),
            "touching" => Dynamic::from(
                lists()
                    .into_iter()
                    .flat_map(|lists| &lists.touching)
                    .map(|other| Dynamic::from(*other))
                    .collect::<Array>(),
            ),
            "entered" => ids(lists().map(|lists| &lists.entered)),
            "exited" => ids(lists().map(|lists| &lists.exited)),
            "player" => Dynamic::from(
                player()
                    .and_then(|player| player.index)
                    .map_or(-1, |index| index as INT),
            ),
            "joined" => Dynamic::from(player().is_some_and(|player| player.joined())),
            "device" => Dynamic::from(ImmutableString::from(
                player()
                    .map(|player| player.device_name())
                    .unwrap_or_default(),
            )),
            "screen" => array(&stage.screen),
            "rect" => {
                let Some(rect) = stage.ui_layout.rects.get(&instance.node) else {
                    return Some(Dynamic::UNIT);
                };
                // Screen pixels for screen-space canvases, canvas units
                // (lower left, size) for world-space ones.
                array(&rect.screen_bounds().unwrap_or_else(|| {
                    let [x, y] = rect.corners[0];
                    [x, y, rect.size[0], rect.size[1]]
                }))
            }
            "hovered" => id(stage, frame.status.hovered),
            "selected" => id(stage, frame.status.selected),
            "select" => Dynamic::from(-2 as INT),
            "join_player" => Dynamic::from(-1 as INT),
            "destroy" => Dynamic::from(self.destroying.contains(&instance.node)),
            _ => return None,
        })
    }

    /// Keep a new `ctx.state`, `ctx.fields` or `ctx.globals`; gives other
    /// values back.
    pub fn keep_map(
        &mut self,
        script: usize,
        key: &str,
        value: Dynamic,
    ) -> Outcome<Option<Dynamic>> {
        let map = |value| crate::behaviors::state_map(key, value);
        match key {
            "globals" => self.globals_room = 0,
            _ => self.scripts[script].room = [0; 2],
        }
        match key {
            "state" => self.scripts[script].state = map(value)?,
            "fields" => self.scripts[script].fields = map(value)?,
            "globals" => self.globals = map(value)?,
            _ => return Ok(Some(value)),
        }
        Ok(None)
    }

    /// Write a script-level property; false for an unknown name.
    pub fn ctx_set(&mut self, script: usize, key: &str, value: &Dynamic) -> Outcome<bool> {
        let node = self.scripts[script].node;
        match key {
            "enabled" => self.scripts[script].enabled = want_flag(key, value)?,
            "game_values" => {
                let list = value.read_lock::<Array>();
                let list = list.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                let mut values = [0.0; 16];
                if list.is_empty() || list.len() > values.len() {
                    return fail(format!(
                        "game_values must be a list of 1 to {} numbers, not {}",
                        values.len(),
                        list.len()
                    ));
                }
                for (own, item) in values.iter_mut().zip(list) {
                    *own = want_number(key, item)?;
                }
                self.stage.game_values = values;
            }
            "fog" => self.stage.fog = want_fog(self.stage.fog, value)?,
            "time_scale" => {
                self.stage.time_scale = want_number(key, value)?.clamp(0.0, 16.0);
            }
            _ if crate::app::APP_KEYS.contains(&key)
                && !["fps", "date", "unix_time"].contains(&key) =>
            {
                self.stage.app.set(key, value)?
            }
            "cursor_visible" => self.stage.cursor.visible = want_flag(key, value)?,
            "cursor_locked" => self.stage.cursor.locked = want_flag(key, value)?,
            "select" => match want(key, "an object id or -1", value, value.as_int().ok())? {
                -2 => {}
                -1 => self.select_request = Some(None),
                id => match self.stage.node_of(id) {
                    Some(id) => self.select_request = Some(Some(id)),
                    None => return fail("select must be an object id or -1"),
                },
            },
            "join_player" => {
                let device = value
                    .as_int()
                    .ok()
                    .filter(|device| (-1..crate::players::MAX_DEVICES as INT).contains(device));
                let device = want(key, "a device 0..4 or -1", value, device)?;
                if device >= 0 && self.join_requests.len() < crate::players::MAX_DEVICES {
                    self.join_requests.push(device as usize);
                }
            }
            "destroy" => {
                let destroy = want_flag(key, value)?;
                self.destroying.retain(|&doomed| doomed != node);
                if destroy {
                    self.destroying.push(node);
                }
            }
            _ if CTX_KEYS.contains(&key) => {
                read_only(key, value, self.ctx_get(script, key).as_ref())?
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// Requests a function left in `ctx.move`, `ctx.add_force`….
    pub fn flush(&mut self, script: usize, wanted: &Map) -> Outcome<()> {
        let node = self.scripts[script].node;
        let Some(index) = self.stage.index.get(&node).copied() else {
            return Ok(());
        };
        for (key, value) in wanted {
            if value.is_unit()
                || !matches!(
                    key.as_str(),
                    "move" | "simple_move" | "add_force" | "add_torque"
                )
            {
                continue;
            }
            let by = want_vector(key, value)?;
            match key.as_str() {
                "add_force" => self.push(index, by, None, "force")?,
                "add_torque" => self.twist(index, by, false)?,
                _ => self.walk(index, key, by)?,
            }
        }
        Ok(())
    }

    /// Character Controller: `move` by a distance, `simple_move` at a speed.
    pub fn walk(&mut self, index: usize, key: &str, by: Vec3) -> Outcome<()> {
        if by.abs().max_element() > 1e6 {
            return fail(format!("{key} is out of range"));
        }
        let node = self.node(index);
        if let Some(physics) = &mut self.stage.physics {
            physics.request(
                node,
                if key == "move" {
                    PhysicsRequest::Move(by)
                } else {
                    PhysicsRequest::SimpleMove(by)
                },
            );
        }
        Ok(())
    }

    pub fn line(&mut self, from: Vec3, to: Vec3, color: [f32; 3], seconds: f32) {
        if self.stage.lines.len() < MAX_DEBUG_LINES {
            self.stage.lines.push(DebugLine {
                from: from.to_array(),
                to: to.to_array(),
                color,
                until: if seconds > 0.0 {
                    self.stage.time + f64::from(seconds)
                } else {
                    f64::NEG_INFINITY
                },
            });
        }
    }

    pub fn save(&mut self, key: &str, value: &Dynamic) -> Outcome<()> {
        if key.is_empty() || key.len() > 128 {
            return fail("a save name has 1…128 characters");
        }
        if self.saves.values.len() >= MAX_SAVES && !self.saves.values.contains_key(key) {
            return fail(format!("at most {MAX_SAVES} values are saved"));
        }
        if let Some(list) = value.read_lock::<crate::buffers::Buffer>() {
            let values = Arc::new(list.read().clone());
            return told(self.saves.set(key, Saved::List(values)));
        }
        let json = want(
            "a saved value",
            "a number, true/false, text, vec3, color, a list or map of them, or bytes, ints or floats by themselves",
            value,
            to_json(value, 0),
        )?;
        if json.to_string().len() > MAX_SAVE_BYTES {
            return fail(format!(
                "save {key}: more than {MAX_SAVE_BYTES} bytes; save big lists as bytes, ints or floats, each by a name of its own"
            ));
        }
        told(self.saves.set(key, Saved::Json(Arc::new(json))))
    }

    pub fn load(&mut self, key: &str, default: Dynamic) -> Outcome<Dynamic> {
        let list = match self.saves.values.get(key) {
            Some(Saved::Json(value)) => return Ok(from_json(value)),
            Some(Saved::List(values)) => (**values).clone(),
            Some(Saved::Stored(stored)) => match stored.read() {
                Ok(values) => values,
                Err(error) => {
                    // The game goes on as if nothing had been saved.
                    self.log
                        .push_as(crate::behaviors::LogKind::Error, None, &error.to_string());
                    return Ok(default);
                }
            },
            None => return Ok(default),
        };
        let list = crate::buffers::Buffer::new(&self.memory, list);
        told(list.map(Dynamic::from))
    }

    /// The first live object with a name or tag, and all of them.
    pub fn find<'a>(&'a self, text: &'a str, tag: bool) -> impl Iterator<Item = u32> + 'a {
        self.stage
            .objects
            .iter()
            .enumerate()
            .filter(move |(index, object)| {
                let known = if tag { &object.tag } else { &object.name };
                known == text && object.extra_of.is_none() && self.stage.alive(*index)
            })
            .map(|(_, object)| object.node)
    }

    /// A child (or its child…) by name.
    pub fn child(&self, index: usize, name: &str) -> INT {
        self.stage
            .subtree(index)
            .into_iter()
            .skip(1)
            .map(|at| &self.stage.objects[at])
            .find(|object| object.name == name && object.extra_of.is_none())
            .map_or(-1, |object| self.stage.id_of(object.node))
    }

    /// The script `name` on an object, by its place among all scripts.
    pub fn script_on(&self, node: INT, name: &str) -> Option<usize> {
        let wanted = self.stage.node_of(node);
        self.scripts
            .iter()
            .enumerate()
            .filter(|(_, script)| Some(script.node) == wanted && !script.destroyed)
            .filter(|(_, script)| crate::behaviors::script_name(&script.path) == name)
            .min_by_key(|(_, script)| script.slot)
            .map(|(index, _)| index)
    }
}

fn to_json(value: &Dynamic, depth: usize) -> Option<serde_json::Value> {
    use serde_json::{json, Value};
    if depth > 8 {
        return None;
    }
    let wide = |v: f32| v.to_string().parse::<f64>().unwrap_or(f64::from(v));
    if value.is_unit() {
        return Some(Value::Null);
    }
    if let Ok(flag) = value.as_bool() {
        return Some(json!(flag));
    }
    if let Ok(number) = value.as_int() {
        return Some(json!(number));
    }
    if let Ok(number) = value.as_float() {
        // Whole numbers keep being numbers with a fraction.
        return number.is_finite().then(|| json!(wide(number)));
    }
    if value.is_string() {
        return value.clone().into_string().ok().map(Value::from);
    }
    if let Some(vector) = value.clone().try_cast::<Vec3>() {
        return Some(json!({ "$vec3": vector.to_array().map(wide) }));
    }
    if let Some(color) = value.clone().try_cast::<Color>() {
        let key = match color.1 {
            Tone::Code => "$code",
            _ => "$color",
        };
        return Some(json!({ key: color.0.map(wide) }));
    }
    if let Some(items) = value.clone().try_cast::<Array>() {
        return items
            .iter()
            .map(|item| to_json(item, depth + 1))
            .collect::<Option<Vec<_>>>()
            .map(Value::Array);
    }
    let map = value.clone().try_cast::<Map>()?;
    map.iter()
        .map(|(key, item)| Some((key.to_string(), to_json(item, depth + 1)?)))
        .collect::<Option<serde_json::Map<_, _>>>()
        .map(Value::Object)
}

fn from_json(value: &serde_json::Value) -> Dynamic {
    use serde_json::Value;
    let part =
        |value: &Value, at: usize| value.get(at).and_then(Value::as_f64).unwrap_or_default() as f32;
    match value {
        Value::Object(map) if map.len() == 1 && map.contains_key("$vec3") => {
            let v = &map["$vec3"];
            vec(Vec3::new(part(v, 0), part(v, 1), part(v, 2)))
        }
        Value::Object(map) if map.len() == 1 && map.contains_key("$color") => {
            let v = &map["$color"];
            Dynamic::from(Color::plain(std::array::from_fn(|at| part(v, at))))
        }
        Value::Object(map) if map.len() == 1 && map.contains_key("$code") => {
            let v = &map["$code"];
            Dynamic::from(Color(std::array::from_fn(|at| part(v, at)), Tone::Code))
        }
        Value::Object(map) => Dynamic::from(
            map.iter()
                .map(|(key, item)| (key.as_str().into(), from_json(item)))
                .collect::<Map>(),
        ),
        Value::Array(items) => Dynamic::from(items.iter().map(from_json).collect::<Array>()),
        other => json_to_dynamic(other),
    }
}

/// Turn by angles in degrees (used by `rotate`).
pub(crate) fn turned(turn: Quat, by: &Dynamic) -> Option<Quat> {
    if let Some(quat) = by.clone().try_cast::<Quat>() {
        return Some((turn * quat).normalize());
    }
    vector(by).map(|angles| (turn * from_degrees(angles)).normalize())
}
