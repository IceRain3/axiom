//! What scripts write: `ctx`, object ids used as objects, script
//! references, and the functions they have. Everything goes through
//! [`Host`]; its lock is never held while a script runs.
use crate::behaviors::{invoke, script_name, LogKind, Message, MAX_MESSAGES};
use crate::buffers::{Buffer, Kind, Values};
use crate::script_host::ManyHit;
use crate::script_host::{
    lock, turned, want, Cell, Host, HostRequest, OneShot, Timer, CTX_KEYS, MAX_TIMERS, OBJECT_KEYS,
    REQUEST_KEYS,
};
use crate::script_math::{color, fail, number, rotation, vector, Outcome};
use crate::stage::own_id;
use glam::Vec3;
use rhai::{Array, Dynamic, Engine, FnPtr, ImmutableString, Map, NativeCallContext, FLOAT, INT};
use std::sync::{Arc, Mutex, PoisonError};

/// The running script: `ctx`.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub script: usize,
    pub node: u32,
    /// The other object of the contact this call is about.
    pub other: Option<INT>,
    /// Values the script puts on `ctx` itself during one call.
    pub locals: Arc<Mutex<Map>>,
}

impl Ctx {
    fn local(&self, key: &str) -> Option<Dynamic> {
        self.locals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    fn set_local(&self, key: &str, value: Dynamic) -> Outcome<()> {
        let mut locals = self.locals.lock().unwrap_or_else(PoisonError::into_inner);
        if locals.len() >= 256 && !locals.contains_key(key) {
            return fail("too many values on ctx; keep them in ctx.state");
        }
        locals.insert(key.into(), value);
        Ok(())
    }
}

/// `ctx.nodes`, kept for scripts of earlier versions.
#[derive(Clone)]
struct Nodes;

/// Another script: `ctx.component(id, "Health")`.
#[derive(Clone)]
struct ScriptRef {
    serial: u64,
    /// Where it was in the list when it was handed out.
    at: usize,
}

impl ScriptRef {
    fn of(host: &Host, at: usize) -> Dynamic {
        Dynamic::from(Self {
            serial: host.scripts[at].serial,
            at,
        })
    }

    fn place(&self, host: &Host) -> Outcome<usize> {
        let mine = |at: usize| {
            let script = host.scripts.get(at);
            script.is_some_and(|script| script.serial == self.serial && !script.destroyed)
        };
        let found = if mine(self.at) {
            Some(self.at)
        } else {
            (0..host.scripts.len()).find(|at| mine(*at))
        };
        match found {
            Some(at) => Ok(at),
            None => fail("the script's object was destroyed"),
        }
    }
}

fn read_ctx(cell: &Cell, ctx: &Ctx, key: &str) -> Outcome<Dynamic> {
    if let Some(local) = ctx.local(key) {
        return Ok(local);
    }
    let host = lock(cell);
    match key {
        "nodes" => return Ok(Dynamic::from(Nodes)),
        "contact" => {
            return Ok(ctx
                .other
                .map_or(Dynamic::UNIT, |other| host.contact(ctx.node, other)))
        }
        // Written as requests; they read as "nothing asked".
        "emit_particles" => return Ok(Dynamic::from(0 as INT)),
        "play_animation" => return Ok(Dynamic::from(ImmutableString::new())),
        "ui_text" | "ui_show" | "ui_value" => return Ok(Dynamic::from(Map::new())),
        _ if REQUEST_KEYS.contains(&key) => return Ok(Dynamic::from(false)),
        _ => {}
    }
    if let Some(value) = host.ctx_get(ctx.script, key) {
        return Ok(value);
    }
    let index = host.at(own_id(ctx.node))?;
    Ok(host.object_get(index, key).unwrap_or(Dynamic::UNIT))
}

fn write_ctx(cell: &Cell, ctx: &Ctx, key: &str, value: Dynamic) -> Outcome<()> {
    if matches!(key, "move" | "simple_move" | "add_force" | "add_torque") {
        if !value.is_unit() && vector(&value).is_none() {
            return fail(format!("{key} must be vec3(x, y, z) or [x, y, z]"));
        }
        return ctx.set_local(key, value);
    }
    let mut host = lock(cell);
    let Some(value) = host.keep_map(ctx.script, key, value)? else {
        return Ok(());
    };
    if host.ctx_set(ctx.script, key, &value)? {
        return Ok(());
    }
    // A destroyed object's last functions may still write to it.
    let Ok(index) = host.at(own_id(ctx.node)) else {
        return Ok(());
    };
    if host.object_set(index, key, &value)? {
        return Ok(());
    }
    drop(host);
    ctx.set_local(key, value)
}

/// What an object method is called on: `ctx` or an object id.
pub(crate) trait Target: Clone + Send + Sync + 'static {
    fn node(&self) -> INT;

    /// A write to one that is not in the game.
    fn gone(&self, error: Box<rhai::EvalAltResult>) -> Outcome<()> {
        Err(error)
    }
}

impl Target for Ctx {
    fn node(&self) -> INT {
        own_id(self.node)
    }

    /// A destroyed object's last functions may still write to it.
    fn gone(&self, _: Box<rhai::EvalAltResult>) -> Outcome<()> {
        Ok(())
    }
}

impl Target for INT {
    fn node(&self) -> INT {
        *self
    }
}

/// Run lifecycle calls a switch or spawn owes.
pub(crate) fn run_owed(
    engine: &Engine,
    cell: &Cell,
    calls: Vec<(usize, &'static str)>,
) -> Outcome<()> {
    for (script, function) in calls {
        if let Err(error) = invoke(engine, cell, script, function, Vec::new(), None) {
            crate::behaviors::fault(cell, script, error)?;
        }
    }
    Ok(())
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    engine.register_type_with_name::<Ctx>("ctx");
    engine.register_type_with_name::<ScriptRef>("script");
    engine.register_type_with_name::<Nodes>("nodes");
    properties(engine, cell);
    object_methods::<Ctx>(engine, cell);
    object_methods::<INT>(engine, cell);
    script_references(engine, cell);
    searching(engine, cell);
    messages(engine, cell);
    time(engine, cell);
    spawning(engine, cell);
    queries(engine, cell);
    many(engine, cell);
    devices(engine, cell);
    hosting(engine, cell);
    random(engine, cell);
    crate::script_mesh::register(engine, cell);
    crate::nav_build::register(engine, cell);
    crate::script_growth::register(engine, cell);
    crate::script_net::register(engine, cell);
    #[cfg(feature = "modules")]
    crate::script_modules::register(engine, cell);
}

/// The place of an object, read and written more often than all else
/// together: without looking for the name among those of the others.
fn places<T: Target>(engine: &mut Engine, cell: &Cell) {
    for (axis, key) in PLACE_KEYS[..3].iter().enumerate() {
        let shared = cell.clone();
        engine.register_get(*key, move |target: &mut T| -> Outcome<Dynamic> {
            let host = lock(&shared);
            Ok(host.axis(host.at(target.node())?, axis))
        });
        let shared = cell.clone();
        engine.register_set(*key, move |target: &mut T, value: Dynamic| {
            let mut host = lock(&shared);
            match host.at(target.node()) {
                Ok(index) => host.set_axis(index, axis, &value),
                Err(error) => target.gone(error),
            }
        });
    }
    let shared = cell.clone();
    engine.register_get(PLACE_KEYS[3], move |target: &mut T| -> Outcome<Vec3> {
        let host = lock(&shared);
        let index = host.at(target.node())?;
        Ok(host.stage.world_of(index).w_axis.truncate())
    });
    let shared = cell.clone();
    engine.register_set(PLACE_KEYS[3], move |target: &mut T, value: Dynamic| {
        let mut host = lock(&shared);
        match host.at(target.node()) {
            Ok(index) => host.set_point(index, &value),
            Err(error) => target.gone(error),
        }
    });
}

const PLACE_KEYS: [&str; 4] = ["x", "y", "z", "position"];

/// Ids in a list of a script.
fn ids(list: &Array) -> impl ExactSizeIterator<Item = Outcome<INT>> + '_ {
    list.iter().map(|id| {
        let id_ = id.as_int().ok();
        want("the list", "of object ids", id, id_)
    })
}

fn floats(name: &str, list: &Buffer) -> Outcome<()> {
    match list.kind() {
        Kind::Floats => Ok(()),
        _ => fail(format!("{name} wants lists made with floats(…)")),
    }
}

/// Many objects or rays in one call: what one of them costs is then the work
/// itself and not the call.
fn many(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn(
        "set_positions",
        move |_: &mut Ctx, objects: Array, places: Buffer| -> Outcome<()> {
            floats("set_positions", &places)?;
            let places = places.read();
            let Values::Floats(places) = &*places else {
                return Ok(());
            };
            lock(&shared).set_positions(ids(&objects), places)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "get_positions",
        move |_: &mut Ctx, objects: Array, places: Buffer| -> Outcome<()> {
            floats("get_positions", &places)?;
            places.change(|places| match places {
                Values::Floats(places) => lock(&shared).positions(ids(&objects), places),
                _ => Ok(()),
            })
        },
    );
    fn cast(
        cell: &Cell,
        ctx: &Ctx,
        [from, ways]: [Buffer; 2],
        distance: &Dynamic,
        options: Option<&Map>,
    ) -> Outcome<Map> {
        floats("raycast_many", &from)?;
        floats("raycast_many", &ways)?;
        let distance = want("raycast_many", "a distance", distance, number(distance))?;
        let host = lock(cell);
        let filter = host.filter(Some(ctx.node), options)?;
        let hits = match (&*from.read(), &*ways.read()) {
            (Values::Floats(from), Values::Floats(ways)) => {
                host.raycast_many(from, ways, distance, filter)?
            }
            _ => Vec::new(),
        };
        let list = |of: &dyn Fn(&ManyHit) -> [f32; 3]| {
            let all = hits.iter();
            let all = all.flat_map(|hit| hit.as_ref().map_or([0.0; 3], of));
            crate::script_host::told(Buffer::new(&host.memory, Values::Floats(all.collect())))
                .map(Dynamic::from)
        };
        let distances = hits.iter().map(|hit| hit.map_or(-1.0, |hit| hit.distance));
        let distances = Values::Floats(distances.collect());
        let distances = crate::script_host::told(Buffer::new(&host.memory, distances))?;
        let ids = hits.iter().map(|hit| hit.map_or(-1, |hit| hit.id));
        let ids: Array = ids.map(Dynamic::from).collect();
        let mut map = Map::new();
        map.insert("ids".into(), Dynamic::from(ids));
        map.insert("distances".into(), Dynamic::from(distances));
        map.insert("points".into(), list(&|hit| hit.point)?);
        map.insert("normals".into(), list(&|hit| hit.normal)?);
        Ok(map)
    }
    let shared = cell.clone();
    engine.register_fn(
        "raycast_many",
        move |ctx: &mut Ctx, from: Buffer, ways: Buffer, distance: Dynamic| {
            cast(&shared, ctx, [from, ways], &distance, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "raycast_many",
        move |ctx: &mut Ctx, from: Buffer, ways: Buffer, distance: Dynamic, options: Map| {
            cast(&shared, ctx, [from, ways], &distance, Some(&options))
        },
    );
}

fn properties(engine: &mut Engine, cell: &Cell) {
    places::<Ctx>(engine, cell);
    places::<INT>(engine, cell);
    let others = OBJECT_KEYS.iter().filter(|key| !PLACE_KEYS.contains(key));
    for &key in others.chain(REQUEST_KEYS) {
        let shared = cell.clone();
        engine.register_get(key, move |target: &mut INT| -> Outcome<Dynamic> {
            let host = lock(&shared);
            let index = host.at(*target)?;
            Ok(host.object_get(index, key).unwrap_or(Dynamic::UNIT))
        });
        let shared = cell.clone();
        engine.register_set(
            key,
            move |target: &mut INT, value: Dynamic| -> Outcome<()> {
                let mut host = lock(&shared);
                let index = host.at(*target)?;
                host.object_set(index, key, &value).map(|_| ())
            },
        );
    }
    let all = CTX_KEYS.iter().chain(OBJECT_KEYS).chain(REQUEST_KEYS);
    for &key in all.filter(|key| !PLACE_KEYS.contains(key)) {
        let shared = cell.clone();
        engine.register_get(key, move |ctx: &mut Ctx| read_ctx(&shared, ctx, key));
        let shared = cell.clone();
        engine.register_set(key, move |ctx: &mut Ctx, value: Dynamic| {
            write_ctx(&shared, ctx, key, value)
        });
    }
    // Any other name: a value of this call only.
    let shared = cell.clone();
    engine.register_indexer_get(move |ctx: &mut Ctx, key: ImmutableString| {
        read_ctx(&shared, ctx, &key)
    });
    let shared = cell.clone();
    engine.register_indexer_set(move |ctx: &mut Ctx, key: ImmutableString, value: Dynamic| {
        write_ctx(&shared, ctx, &key, value)
    });
    let shared = cell.clone();
    engine.register_fn("contains", move |ctx: &mut Ctx, key: ImmutableString| {
        read_ctx(&shared, ctx, &key).map(|value| !value.is_unit())
    });
    engine.register_fn("to_string", |ctx: &mut Ctx| format!("ctx({})", ctx.node));
    engine.register_fn("to_debug", |ctx: &mut Ctx| format!("ctx({})", ctx.node));
    let shared = cell.clone();
    engine.register_fn("position_of", move |_: &mut Nodes, id: INT| -> Dynamic {
        let host = lock(&shared);
        host.stage
            .node_of(id)
            .and_then(|node| host.stage.live(node))
            .map_or_else(
                || Dynamic::from(Array::new()),
                |index| Dynamic::from(host.stage.world_of(index).w_axis.truncate()),
            )
    });
}

/// Register a method that needs the object's index and the host.
macro_rules! method {
    ($engine:expr, $cell:expr, $target:ty, $name:expr, |$host:ident, $index:ident $(, $arg:ident : $kind:ty)*| -> $out:ty $body:block) => {{
        let shared = $cell.clone();
        $engine.register_fn($name, move |target: &mut $target $(, $arg: $kind)*| -> $out {
            #[allow(unused_mut)]
            let mut $host = lock(&shared);
            let $index = $host.at(target.node())?;
            $body
        });
    }};
}

fn object_methods<T: Target>(engine: &mut Engine, cell: &Cell) {
    // Moving and turning.
    method!(engine, cell, T, "translate", |host,
                                           at,
                                           by: Dynamic|
     -> Outcome<()> {
        let by = want("translate", "vec3(x, y, z)", &by, vector(&by))?;
        let from = host.stage.world_of(at).w_axis.truncate();
        host.set_position(at, from + by)
    });
    method!(engine, cell, T, "translate_local", |host,
                                                 at,
                                                 by: Dynamic|
     -> Outcome<()> {
        let by = want("translate_local", "vec3(x, y, z)", &by, vector(&by))?;
        let from = host.stage.world_of(at).w_axis.truncate();
        let by = host.world_rotation(at) * by;
        host.set_position(at, from + by)
    });
    method!(engine, cell, T, "rotate", |host,
                                        at,
                                        by: Dynamic|
     -> Outcome<()> {
        let turn = turned(host.world_rotation(at), &by);
        let turn = want("rotate", "angles vec3(x, y, z) or a quat", &by, turn)?;
        host.set_rotation(at, turn)
    });
    method!(engine, cell, T, "rotate_around", |host,
                                               at,
                                               center: Dynamic,
                                               axis: Dynamic,
                                               degrees: Dynamic|
     -> Outcome<()> {
        let center = host.point("rotate_around", &center)?;
        let axis = want("rotate_around", "an axis vec3", &axis, vector(&axis))?;
        let degrees = want("rotate_around", "degrees", &degrees, number(&degrees))?;
        let by = glam::Quat::from_axis_angle(axis.normalize_or(Vec3::Y), degrees.to_radians());
        let from = host.stage.world_of(at).w_axis.truncate();
        let turn = by * host.world_rotation(at);
        host.set_position(at, center + by * (from - center))?;
        host.set_rotation(at, turn)
    });
    method!(engine, cell, T, "teleport", |host,
                                          at,
                                          target: Dynamic|
     -> Outcome<()> {
        let point = host.point("teleport", &target)?;
        host.set_position(at, point)?;
        host.stage.smooth.teleported.insert(at);
        Ok(())
    });
    method!(engine, cell, T, "controller_fits", |host,
                                                 at,
                                                 height: Dynamic|
     -> Outcome<bool> {
        let height = want("controller_fits", "a height", &height, number(&height))?;
        if host.stage.controller_shape(at).is_none() {
            return fail("controller_fits needs a Character Controller");
        }
        crate::script_host::told(host.stage.controller_fits(at, height))
    });
    method!(engine, cell, T, "look_at", |host,
                                         at,
                                         target: Dynamic|
     -> Outcome<()> {
        let point = host.point("look_at", &target)?;
        host.look_at(at, point)
    });
    method!(engine, cell, T, "distance_to", |host,
                                             at,
                                             target: Dynamic|
     -> Outcome<FLOAT> {
        let point = host.point("distance_to", &target)?;
        Ok(host.stage.world_of(at).w_axis.truncate().distance(point))
    });
    method!(engine, cell, T, "direction_to", |host,
                                              at,
                                              target: Dynamic|
     -> Outcome<Vec3> {
        let point = host.point("direction_to", &target)?;
        Ok((point - host.stage.world_of(at).w_axis.truncate()).normalize_or_zero())
    });
    method!(engine, cell, T, "to_world", |host,
                                          at,
                                          point: Dynamic|
     -> Outcome<Vec3> {
        let point = want("to_world", "vec3(x, y, z)", &point, vector(&point))?;
        Ok(host.stage.world_of(at).transform_point3(point))
    });
    method!(engine, cell, T, "to_local", |host,
                                          at,
                                          point: Dynamic|
     -> Outcome<Vec3> {
        let point = want("to_local", "vec3(x, y, z)", &point, vector(&point))?;
        Ok(host.stage.world_of(at).inverse().transform_point3(point))
    });
    method!(
        engine,
        cell,
        T,
        "direction_to_world",
        |host, at, v: Dynamic| -> Outcome<Vec3> {
            let v = want("direction_to_world", "vec3(x, y, z)", &v, vector(&v))?;
            Ok(host.world_rotation(at) * v)
        }
    );
    method!(
        engine,
        cell,
        T,
        "direction_to_local",
        |host, at, v: Dynamic| -> Outcome<Vec3> {
            let v = want("direction_to_local", "vec3(x, y, z)", &v, vector(&v))?;
            Ok(host.world_rotation(at).inverse() * v)
        }
    );
    // Physics.
    method!(engine, cell, T, "add_force", |host,
                                           at,
                                           by: Dynamic|
     -> Outcome<()> {
        let by = want("add_force", "vec3(x, y, z)", &by, vector(&by))?;
        host.push(at, by, None, "force")
    });
    method!(engine, cell, T, "add_force", |host,
                                           at,
                                           by: Dynamic,
                                           mode: ImmutableString|
     -> Outcome<()> {
        let by = want("add_force", "vec3(x, y, z)", &by, vector(&by))?;
        host.push(at, by, None, &mode)
    });
    method!(engine, cell, T, "add_impulse", |host,
                                             at,
                                             by: Dynamic|
     -> Outcome<()> {
        let by = want("add_impulse", "vec3(x, y, z)", &by, vector(&by))?;
        host.push(at, by, None, "impulse")
    });
    method!(engine, cell, T, "add_impulse_at", |host,
                                                at,
                                                by: Dynamic,
                                                point: Dynamic|
     -> Outcome<()> {
        let by = want("add_impulse_at", "vec3(x, y, z)", &by, vector(&by))?;
        let point = host.point("add_impulse_at", &point)?;
        host.push(at, by, Some(point), "impulse")
    });
    method!(engine, cell, T, "add_torque", |host,
                                            at,
                                            by: Dynamic|
     -> Outcome<()> {
        let by = want("add_torque", "vec3(x, y, z)", &by, vector(&by))?;
        host.twist(at, by, false)
    });
    method!(engine, cell, T, "add_explosion", |host,
                                               at,
                                               force: Dynamic,
                                               center: Dynamic,
                                               radius: Dynamic|
     -> Outcome<()> {
        let force = want("add_explosion", "a number", &force, number(&force))?;
        let radius = want("add_explosion", "a radius", &radius, number(&radius))?;
        let center = host.point("add_explosion", &center)?;
        let from = host.stage.world_of(at).w_axis.truncate();
        let away = from - center;
        let near = 1.0 - away.length() / radius.max(1e-3);
        if near <= 0.0 {
            return Ok(());
        }
        let push = away.normalize_or(Vec3::Y) * force * near;
        host.push(at, push, None, "impulse")
    });
    method!(engine, cell, T, "move_by", |host,
                                         at,
                                         by: Dynamic|
     -> Outcome<()> {
        let by = want("move_by", "vec3(x, y, z)", &by, vector(&by))?;
        host.walk(at, "move", by)
    });
    // Agents.
    method!(engine, cell, T, "go_to", |host,
                                       at,
                                       target: Dynamic|
     -> Outcome<()> {
        host.object_set(at, "destination", &target).map(|_| ())
    });
    method!(engine, cell, T, "stop", |host, at| -> Outcome<()> {
        host.object_set(at, "destination", &Dynamic::UNIT)
            .map(|_| ())
    });
    // Sounds, particles, animation, video.
    for &key in REQUEST_KEYS
        .iter()
        .filter(|key| {
            key.starts_with("play") || key.starts_with("stop") || key.starts_with("pause")
        })
        .filter(|key| **key != "play_animation")
    {
        method!(engine, cell, T, key, |host, at| -> Outcome<()> {
            host.request(at, key, &Dynamic::TRUE)
        });
    }
    for key in ["play_animation", "emit_particles"] {
        method!(engine, cell, T, key, |host,
                                       at,
                                       value: Dynamic|
         -> Outcome<()> {
            host.request(at, key, &value)
        });
    }
    method!(
        engine,
        cell,
        T,
        "play_animation",
        |host, at, clip: ImmutableString, seconds: Dynamic| -> Outcome<()> {
            host.cross_fade(at, &clip, &seconds)
        }
    );
    crate::script_animation::register::<T>(engine, cell);
    let one_shot = |host: &mut Host, node: INT, volume: f32| {
        if host.one_shots.len() < 64 {
            host.one_shots.push_back(OneShot {
                node: node as u32,
                volume: volume.clamp(0.0, 1.0),
            });
        }
    };
    let shared = cell.clone();
    engine.register_fn("play_one_shot", move |target: &mut T| -> Outcome<()> {
        let mut host = lock(&shared);
        host.at(target.node())?;
        one_shot(&mut host, target.node(), 1.0);
        Ok(())
    });
    let shared = cell.clone();
    engine.register_fn(
        "play_one_shot",
        move |target: &mut T, volume: Dynamic| -> Outcome<()> {
            let mut host = lock(&shared);
            host.at(target.node())?;
            let volume = want("play_one_shot", "a volume", &volume, number(&volume))?;
            one_shot(&mut host, target.node(), volume);
            Ok(())
        },
    );
    // Hierarchy and components.
    method!(engine, cell, T, "child", |host,
                                       at,
                                       name: ImmutableString|
     -> Outcome<INT> {
        Ok(host.child(at, &name))
    });
    method!(engine, cell, T, "is_child_of", |host,
                                             at,
                                             parent: INT|
     -> Outcome<bool> {
        let parent = host.at(parent)?;
        Ok(at != parent && host.stage.subtree(parent).contains(&at))
    });
    let shared = cell.clone();
    engine.register_fn(
        "component",
        move |target: &mut T, name: ImmutableString| -> Dynamic {
            let host = lock(&shared);
            host.script_on(target.node(), &name)
                .map_or(Dynamic::UNIT, |script| ScriptRef::of(&host, script))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "has_script",
        move |target: &mut T, name: ImmutableString| -> bool {
            lock(&shared).script_on(target.node(), &name).is_some()
        },
    );
    // Destroying and switching.
    method!(engine, cell, T, "destroy", |host, at| -> Outcome<()> {
        host.destroy_later(at, 0.0);
        Ok(())
    });
    method!(engine, cell, T, "destroy", |host,
                                         at,
                                         after: Dynamic|
     -> Outcome<()> {
        let after = want("destroy", "seconds", &after, number(&after))?;
        host.destroy_later(at, after);
        Ok(())
    });
    let shared = cell.clone();
    engine.register_fn(
        "set_active",
        move |context: NativeCallContext, target: &mut T, active: bool| -> Outcome<()> {
            let calls = {
                let mut host = lock(&shared);
                let index = host.at(target.node())?;
                host.set_active(index, active)?
            };
            run_owed(context.engine(), &shared, calls)
        },
    );
    // Messages: `other.send("on_hit", 5)` arrives in the events phase,
    // `other.invoke("hit", 5)` runs now and returns what it returns.
    let shared = cell.clone();
    engine.register_fn("send", move |target: &mut T, function: ImmutableString| {
        post(
            &mut lock(&shared),
            Some(target.node()),
            function,
            Dynamic::UNIT,
        );
    });
    let shared = cell.clone();
    engine.register_fn(
        "send",
        move |target: &mut T, function: ImmutableString, value: Dynamic| {
            post(&mut lock(&shared), Some(target.node()), function, value);
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "invoke",
        move |context: NativeCallContext, target: &mut T, function: ImmutableString| {
            call_object(context.engine(), &shared, target.node(), &function, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "invoke",
        move |context: NativeCallContext,
              target: &mut T,
              function: ImmutableString,
              value: Dynamic| {
            call_object(
                context.engine(),
                &shared,
                target.node(),
                &function,
                Some(value),
            )
        },
    );
}

/// Call a function of every script on an object that has it; the value of
/// the first one.
fn call_object(
    engine: &Engine,
    cell: &Cell,
    node: INT,
    function: &str,
    value: Option<Dynamic>,
) -> Outcome<Dynamic> {
    let scripts: Vec<usize> = {
        let host = lock(cell);
        let index = host.at(node)?;
        let own = host.stage.objects[index].node;
        let mut scripts: Vec<usize> = (0..host.scripts.len())
            .filter(|&at| {
                let script = &host.scripts[at];
                script.node == own && !script.destroyed && script.has(function)
            })
            .collect();
        scripts.sort_by_key(|&at| host.scripts[at].slot);
        scripts
    };
    if scripts.is_empty() {
        return fail(format!(
            "invoke: no script on object {node} has fn {function}(ctx{})",
            if value.is_some() { ", value" } else { "" }
        ));
    }
    let mut first = None;
    for script in scripts {
        let result = invoke(
            engine,
            cell,
            script,
            function,
            value.clone().into_iter().collect(),
            None,
        )?;
        first.get_or_insert(result);
    }
    Ok(first
        .filter(|value| !value.is::<Ctx>())
        .unwrap_or(Dynamic::UNIT))
}

fn script_references(engine: &mut Engine, cell: &Cell) {
    crate::script_state::register(engine, cell);
    fn read(host: &Host, script: usize, key: &str) -> Dynamic {
        let instance = &host.scripts[script];
        match key {
            "fields" => Dynamic::from(instance.fields.clone()),
            "state" => Dynamic::from(instance.state.clone()),
            "enabled" => Dynamic::from(instance.enabled),
            "slot" => Dynamic::from(instance.slot as INT),
            "id" => Dynamic::from(host.stage.id_of(instance.node)),
            "script" => Dynamic::from(ImmutableString::from(script_name(&instance.path))),
            _ => instance
                .state
                .get(key)
                .or_else(|| instance.fields.get(key))
                .cloned()
                .unwrap_or(Dynamic::UNIT),
        }
    }
    fn write(host: &mut Host, script: usize, key: &str, value: Dynamic) -> Outcome<()> {
        if matches!(key, "fields" | "state") {
            return host.keep_map(script, key, value).map(|_| ());
        }
        if key == "enabled" {
            return host.ctx_set(script, key, &value).map(|_| ());
        }
        if matches!(key, "slot" | "id" | "script") {
            return fail(format!("{key} can only be read"));
        }
        let instance = &host.scripts[script];
        let part = if !instance.state.contains_key(key) && instance.fields.contains_key(key) {
            "fields"
        } else {
            "state"
        };
        host.set_field(script, part, key, value)
    }
    for key in ["fields", "state", "enabled", "slot", "id", "script"] {
        let shared = cell.clone();
        engine.register_get(key, move |target: &mut ScriptRef| {
            let host = lock(&shared);
            Ok::<_, Box<rhai::EvalAltResult>>(read(&host, target.place(&host)?, key))
        });
        let shared = cell.clone();
        engine.register_set(key, move |target: &mut ScriptRef, value: Dynamic| {
            let mut host = lock(&shared);
            let script = target.place(&host)?;
            write(&mut host, script, key, value)
        });
    }
    // `health.hp`: a value of its state, else a public field.
    let shared = cell.clone();
    engine.register_indexer_get(move |target: &mut ScriptRef, key: ImmutableString| {
        let host = lock(&shared);
        Ok::<_, Box<rhai::EvalAltResult>>(read(&host, target.place(&host)?, &key))
    });
    let shared = cell.clone();
    engine.register_indexer_set(
        move |target: &mut ScriptRef, key: ImmutableString, value: Dynamic| {
            let mut host = lock(&shared);
            let script = target.place(&host)?;
            write(&mut host, script, &key, value)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "invoke",
        move |context: NativeCallContext, target: &mut ScriptRef, function: ImmutableString| {
            let script = target.place(&lock(&shared))?;
            call_script(context.engine(), &shared, script, &function, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "invoke",
        move |context: NativeCallContext,
              target: &mut ScriptRef,
              function: ImmutableString,
              value: Dynamic| {
            let script = target.place(&lock(&shared))?;
            call_script(context.engine(), &shared, script, &function, Some(value))
        },
    );
}

fn call_script(
    engine: &Engine,
    cell: &Cell,
    script: usize,
    function: &str,
    value: Option<Dynamic>,
) -> Outcome<Dynamic> {
    {
        let host = lock(cell);
        let instance = &host.scripts[script];
        if instance.destroyed {
            return fail("the script's object was destroyed");
        }
        if !instance.has(function) {
            return fail(format!(
                "{} has no fn {function}(ctx{})",
                script_name(&instance.path),
                if value.is_some() { ", value" } else { "" }
            ));
        }
    }
    let result = invoke(
        engine,
        cell,
        script,
        function,
        value.into_iter().collect(),
        None,
    )?;
    Ok(if result.is::<Ctx>() {
        Dynamic::UNIT
    } else {
        result
    })
}

fn searching(engine: &mut Engine, cell: &Cell) {
    for (one, all, tag) in [
        ("find", "find_all", false),
        ("find_tag", "find_all_tag", true),
    ] {
        let shared = cell.clone();
        engine.register_fn(one, move |_: &mut Ctx, text: ImmutableString| -> INT {
            let host = lock(&shared);
            let found = host.find(&text, tag).next();
            found.map_or(-1, |node| host.stage.id_of(node))
        });
        let shared = cell.clone();
        engine.register_fn(all, move |_: &mut Ctx, text: ImmutableString| -> Array {
            let host = lock(&shared);
            let found = host.find(&text, tag);
            found
                .map(|node| Dynamic::from(host.stage.id_of(node)))
                .collect()
        });
    }
    // The object holding a script (a singleton's home), and all of them.
    fn holders(host: &Host, name: &str) -> Vec<u32> {
        let mut nodes: Vec<u32> = host
            .scripts
            .iter()
            .filter(|script| !script.destroyed && script_name(&script.path) == name)
            .filter(|script| host.stage.live(script.node).is_some())
            .map(|script| script.node)
            .collect();
        nodes.sort_unstable();
        nodes.dedup();
        nodes
    }
    let shared = cell.clone();
    engine.register_fn(
        "find_script",
        move |_: &mut Ctx, name: ImmutableString| -> INT {
            let host = lock(&shared);
            let found = holders(&host, &name);
            found.first().map_or(-1, |&node| host.stage.id_of(node))
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "find_all_scripts",
        move |_: &mut Ctx, name: ImmutableString| -> Array {
            let host = lock(&shared);
            let found = holders(&host, &name).into_iter();
            found
                .map(|node| Dynamic::from(host.stage.id_of(node)))
                .collect()
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "component",
        move |_: &mut Ctx, id: INT, script: ImmutableString| -> Dynamic {
            let host = lock(&shared);
            host.script_on(id, &script)
                .map_or(Dynamic::UNIT, |script| ScriptRef::of(&host, script))
        },
    );
    let shared = cell.clone();
    engine.register_fn("exists", move |_: &mut Ctx, id: INT| -> bool {
        lock(&shared).at(id).is_ok()
    });
}

fn post(host: &mut Host, to: Option<INT>, function: ImmutableString, value: Dynamic) {
    if function.is_empty() || host.messages.len() >= MAX_MESSAGES {
        return;
    }
    host.messages.push(Message {
        // An id of no object reaches nobody.
        to: to.map(|to| host.stage.node_of(to).unwrap_or(0)),
        function: function.to_string(),
        value,
    });
}

fn messages(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn(
        "send",
        move |_: &mut Ctx, to: INT, function: ImmutableString, value: Dynamic| {
            post(&mut lock(&shared), Some(to), function, value);
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "send",
        move |_: &mut Ctx, to: INT, function: ImmutableString| {
            post(&mut lock(&shared), Some(to), function, Dynamic::UNIT);
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "broadcast",
        move |_: &mut Ctx, function: ImmutableString, value: Dynamic| {
            post(&mut lock(&shared), None, function, value);
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "broadcast",
        move |_: &mut Ctx, function: ImmutableString| {
            post(&mut lock(&shared), None, function, Dynamic::UNIT);
        },
    );
}

/// A function by name, `Fn("name")` or `|ctx| …`.
fn function_name(value: &Dynamic) -> Outcome<String> {
    let name = value
        .clone()
        .into_string()
        .ok()
        .or_else(|| {
            value
                .clone()
                .try_cast::<FnPtr>()
                .map(|function| function.fn_name().to_owned())
        })
        .filter(|name| !name.is_empty());
    want("the function", "a function name", value, name)
}

fn time(engine: &mut Engine, cell: &Cell) {
    fn add(
        cell: &Cell,
        ctx: &Ctx,
        function: &Dynamic,
        delay: Option<&Dynamic>,
        value: Dynamic,
        every: bool,
        step: Option<INT>,
    ) -> Outcome<()> {
        let function = function_name(function)?;
        let delay = match delay {
            Some(delay) => want("the delay", "seconds", delay, number(delay))?.max(0.0),
            None => 0.0,
        };
        let mut host = lock(cell);
        if !host.scripts[ctx.script].has(&function) {
            return fail(format!("there is no fn {function}(ctx) in this script"));
        }
        if host.timers.len() >= MAX_TIMERS {
            return fail("too many timers");
        }
        if step.is_some() {
            // One routine of a name at a time: it starts again.
            host.timers.retain(|timer| {
                timer.script != ctx.script || timer.step.is_none() || timer.function != function
            });
        }
        let due = host.stage.time + f64::from(delay);
        host.timers.push(Timer {
            script: ctx.script,
            function,
            value,
            due,
            every: every.then_some(delay.max(crate::FIXED_DT as f32)),
            step,
        });
        Ok(())
    }
    for (name, every) in [("after", false), ("every", true)] {
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |ctx: &mut Ctx, delay: Dynamic, function: Dynamic| {
                add(
                    &shared,
                    ctx,
                    &function,
                    Some(&delay),
                    Dynamic::UNIT,
                    every,
                    None,
                )
            },
        );
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |ctx: &mut Ctx, delay: Dynamic, function: Dynamic, value: Dynamic| {
                add(&shared, ctx, &function, Some(&delay), value, every, None)
            },
        );
    }
    // A routine: fn blink(ctx, step) returns the seconds until its next
    // step, or nothing to end.
    let shared = cell.clone();
    engine.register_fn("run", move |ctx: &mut Ctx, function: Dynamic| {
        add(&shared, ctx, &function, None, Dynamic::UNIT, false, Some(0))
    });
    let shared = cell.clone();
    engine.register_fn(
        "cancel",
        move |ctx: &mut Ctx, function: Dynamic| -> Outcome<()> {
            let function = function_name(&function)?;
            lock(&shared)
                .timers
                .retain(|timer| timer.script != ctx.script || timer.function != function);
            Ok(())
        },
    );
    let shared = cell.clone();
    engine.register_fn("cancel_all", move |ctx: &mut Ctx| {
        lock(&shared)
            .timers
            .retain(|timer| timer.script != ctx.script);
    });
    let shared = cell.clone();
    engine.register_fn(
        "is_waiting",
        move |ctx: &mut Ctx, function: Dynamic| -> Outcome<bool> {
            let function = function_name(&function)?;
            Ok(lock(&shared)
                .timers
                .iter()
                .any(|timer| timer.script == ctx.script && timer.function == function))
        },
    );
}

fn spawning(engine: &mut Engine, cell: &Cell) {
    fn spawn(
        engine: &Engine,
        cell: &Cell,
        path: &str,
        at: Option<Dynamic>,
        turn: Option<Dynamic>,
        parent: Option<INT>,
    ) -> Outcome<INT> {
        let spawned = {
            let mut host = lock(cell);
            let at = match &at {
                Some(value) if !value.is_unit() => Some(host.point("instantiate", value)?),
                _ => None,
            };
            let turn = match &turn {
                Some(value) if !value.is_unit() => Some(want(
                    "instantiate rotation",
                    "angles vec3(x, y, z) or a quat",
                    value,
                    rotation(value),
                )?),
                _ => None,
            };
            let parent = match parent {
                Some(parent) if parent >= 0 => Some(host.at(parent)?),
                _ => None,
            };
            let path = path.trim();
            if path.is_empty() {
                return fail("instantiate: no prefab is chosen (the field is empty)");
            }
            let wanted = crate::growth::Wanted::prefab(path);
            host.spawn(&wanted, at, turn, parent)?
        };
        match spawned {
            Some((id, calls)) => {
                run_owed(engine, cell, calls)?;
                Ok(id)
            }
            None => Ok(-1),
        }
    }
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext, _: &mut Ctx, path: ImmutableString| {
            spawn(context.engine(), &shared, &path, None, None, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext, _: &mut Ctx, path: ImmutableString, at: Dynamic| {
            spawn(context.engine(), &shared, &path, Some(at), None, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext,
              _: &mut Ctx,
              path: ImmutableString,
              at: Dynamic,
              turn: Dynamic| {
            spawn(context.engine(), &shared, &path, Some(at), Some(turn), None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "instantiate",
        move |context: NativeCallContext,
              _: &mut Ctx,
              path: ImmutableString,
              at: Dynamic,
              turn: Dynamic,
              parent: INT| {
            spawn(
                context.engine(),
                &shared,
                &path,
                Some(at),
                Some(turn),
                Some(parent),
            )
        },
    );
    // How many more can be spawned now.
    let shared = cell.clone();
    engine.register_fn(
        "prefabs_left",
        move |_: &mut Ctx, path: ImmutableString| -> INT {
            lock(&shared).left_of(&crate::growth::Wanted::prefab(&path)) as INT
        },
    );
}

fn queries(engine: &mut Engine, cell: &Cell) {
    type Options = Option<Map>;
    fn cast(
        cell: &Cell,
        ctx: &Ctx,
        [origin, direction, distance]: [Dynamic; 3],
        options: Options,
        all: bool,
    ) -> Outcome<Dynamic> {
        let host = lock(cell);
        let origin = host.point("raycast origin", &origin)?;
        let direction = want(
            "raycast direction",
            "vec3(x, y, z)",
            &direction,
            vector(&direction),
        )?;
        let distance = want("raycast distance", "a number", &distance, number(&distance))?;
        let own = Some(ctx.node);
        if all {
            host.raycast_all(own, origin, direction, distance, options.as_ref())
                .map(Dynamic::from)
        } else {
            host.raycast(own, origin, direction, distance, options.as_ref())
        }
    }
    for (name, all) in [("raycast", false), ("raycast_all", true)] {
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |ctx: &mut Ctx, origin: Dynamic, direction: Dynamic, distance: Dynamic| {
                cast(&shared, ctx, [origin, direction, distance], None, all)
            },
        );
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |ctx: &mut Ctx,
                  origin: Dynamic,
                  direction: Dynamic,
                  distance: Dynamic,
                  options: Map| {
                cast(
                    &shared,
                    ctx,
                    [origin, direction, distance],
                    Some(options),
                    all,
                )
            },
        );
    }
    // Whether nothing stands between two points or objects.
    let shared = cell.clone();
    engine.register_fn(
        "can_see",
        move |ctx: &mut Ctx, target: Dynamic| -> Outcome<bool> {
            let host = lock(&shared);
            let from = host.point("can_see", &Dynamic::from(own_id(ctx.node)))?;
            let to = host.point("can_see", &target)?;
            let mut options = Map::new();
            options.insert("triggers".into(), Dynamic::FALSE);
            let hit = host.raycast(
                Some(ctx.node),
                from,
                to - from,
                from.distance(to),
                Some(&options),
            )?;
            let seen = hit
                .try_cast::<Map>()
                .and_then(|hit| hit.get("id")?.as_int().ok());
            Ok(seen.is_none() || seen == target.as_int().ok())
        },
    );
    fn sphere(
        cell: &Cell,
        ctx: &Ctx,
        [origin, radius, direction, distance]: [Dynamic; 4],
        options: Options,
    ) -> Outcome<Dynamic> {
        let host = lock(cell);
        let origin = host.point("sphere_cast origin", &origin)?;
        let radius = want("sphere_cast radius", "a number", &radius, number(&radius))?;
        let direction = want(
            "sphere_cast direction",
            "vec3(x, y, z)",
            &direction,
            vector(&direction),
        )?;
        let distance = want(
            "sphere_cast distance",
            "a number",
            &distance,
            number(&distance),
        )?;
        host.sphere_cast(
            Some(ctx.node),
            origin,
            radius,
            direction,
            distance,
            options.as_ref(),
        )
    }
    let shared = cell.clone();
    engine.register_fn(
        "sphere_cast",
        move |ctx: &mut Ctx,
              origin: Dynamic,
              radius: Dynamic,
              direction: Dynamic,
              distance: Dynamic| {
            sphere(&shared, ctx, [origin, radius, direction, distance], None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "sphere_cast",
        move |ctx: &mut Ctx,
              origin: Dynamic,
              radius: Dynamic,
              direction: Dynamic,
              distance: Dynamic,
              options: Map| {
            sphere(
                &shared,
                ctx,
                [origin, radius, direction, distance],
                Some(options),
            )
        },
    );
    fn overlap(
        cell: &Cell,
        ctx: &Ctx,
        center: &Dynamic,
        radius: &Dynamic,
        options: Options,
    ) -> Outcome<Array> {
        let host = lock(cell);
        let center = host.point("overlap_sphere", center)?;
        let radius = want("overlap_sphere radius", "a number", radius, number(radius))?;
        host.overlap_sphere(Some(ctx.node), center, radius, options.as_ref())
    }
    let shared = cell.clone();
    engine.register_fn(
        "overlap_sphere",
        move |ctx: &mut Ctx, center: Dynamic, radius: Dynamic| {
            overlap(&shared, ctx, &center, &radius, None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "overlap_sphere",
        move |ctx: &mut Ctx, center: Dynamic, radius: Dynamic, options: Map| {
            overlap(&shared, ctx, &center, &radius, Some(options))
        },
    );
    // Details of the contact with another object.
    let shared = cell.clone();
    engine.register_fn("contact_with", move |ctx: &mut Ctx, other: INT| {
        lock(&shared).contact(ctx.node, other)
    });
}

/// Seconds that `ctx.listen_key` waits, when not told.
const LISTEN: f32 = 10.0;

/// Keys the player chooses.
fn bindings(engine: &mut Engine, cell: &Cell) {
    use crate::bindings::Bindings;
    fn with<R>(
        cell: &Cell,
        work: impl FnOnce(&mut Bindings, &mut crate::app::AppChoices) -> Outcome<R>,
    ) -> Outcome<R> {
        let mut host = lock(cell);
        let stage = &mut host.stage;
        match &mut stage.bindings {
            Some(bindings) => work(bindings, &mut stage.app.chosen),
            None => fail("the keys of actions can be changed in a game with input settings only"),
        }
    }
    let names = |value: Option<&Dynamic>| -> Outcome<Option<Vec<String>>> {
        let Some(value) = value else {
            return Ok(None);
        };
        let wrong = || fail("the keys of an action are a list of names, like [\"W\", \"Up\"]");
        let Some(list) = value.read_lock::<rhai::Array>() else {
            return wrong();
        };
        let list = list.iter().map(|name| name.clone().into_string());
        list.collect::<std::result::Result<_, _>>()
            .map(Some)
            .or_else(|_| wrong())
    };
    let list = |names: Vec<String>| -> Dynamic {
        Dynamic::from(
            names
                .into_iter()
                .map(Dynamic::from)
                .collect::<rhai::Array>(),
        )
    };
    let shared = cell.clone();
    engine.register_fn(
        "bindings",
        move |_: &mut Ctx, action: ImmutableString| -> Outcome<Dynamic> {
            with(&shared, |bindings, _| {
                let Some(keys) = bindings.now(&action) else {
                    return Ok(Dynamic::UNIT);
                };
                let mut map = Map::new();
                map.insert("minus".into(), list(keys.minus));
                map.insert("plus".into(), list(keys.plus));
                Ok(Dynamic::from(map))
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "set_bindings",
        move |_: &mut Ctx, action: ImmutableString, keys: Dynamic| -> Outcome<()> {
            let (minus, plus) = match keys.read_lock::<Map>() {
                Some(map) => {
                    if let Some(other) = map
                        .keys()
                        .find(|key| !["minus", "plus"].contains(&key.as_str()))
                    {
                        return fail(format!(
                            "the keys of an action are minus and plus, not {other}"
                        ));
                    }
                    (names(map.get("minus"))?, names(map.get("plus"))?)
                }
                None => (None, names(Some(&keys))?),
            };
            with(&shared, |bindings, chosen| {
                bindings.set(chosen, &action, minus, plus)
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn("reset_bindings", move |_: &mut Ctx| -> Outcome<()> {
        with(&shared, |bindings, chosen| bindings.reset(chosen, None))
    });
    let shared = cell.clone();
    engine.register_fn(
        "reset_bindings",
        move |_: &mut Ctx, action: ImmutableString| -> Outcome<()> {
            with(&shared, |bindings, chosen| {
                bindings.reset(chosen, Some(&action))
            })
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "key_actions",
        move |_: &mut Ctx, key: ImmutableString| -> Outcome<Dynamic> {
            with(&shared, |bindings, _| {
                let users = bindings.users(&known_key(&key)?);
                Ok(list(users.into_iter().map(str::to_owned).collect()))
            })
        },
    );
    fn known_key(name: &str) -> Outcome<String> {
        if axiom_input::keys::is_control_name(name) {
            return Ok(name.to_owned());
        }
        let known = crate::stage::key_name(name);
        if axiom_input::keys::is_control_name(&known) || known == "Escape" {
            return Ok(known);
        }
        fail(format!("there is no key {name}"))
    }
    let title = |key: &str, language: &str| -> Outcome<String> {
        let key = known_key(key)?;
        match language {
            "ru" | "en" => Ok(axiom_input::keys::title(&key, language == "ru")),
            _ => fail(format!(
                "keys have titles in \"ru\" and \"en\", not in \"{language}\""
            )),
        }
    };
    engine.register_fn("key_title", move |_: &mut Ctx, key: ImmutableString| {
        title(&key, "en")
    });
    engine.register_fn(
        "key_title",
        move |_: &mut Ctx, key: ImmutableString, language: ImmutableString| title(&key, &language),
    );
    fn listen(cell: &Cell, ctx: &Ctx, seconds: f32, sticks: bool) -> Outcome<()> {
        if !(0.1..=600.0).contains(&seconds) {
            return fail(format!(
                "listen_key waits 0.1 to 600 seconds, not {seconds}"
            ));
        }
        let node = ctx.node;
        with(cell, |bindings, _| {
            bindings.listen(node, f64::from(seconds), sticks);
            Ok(())
        })
    }
    let shared = cell.clone();
    engine.register_fn("listen_key", move |ctx: &mut Ctx| {
        listen(&shared, ctx, LISTEN, false)
    });
    let shared = cell.clone();
    engine.register_fn(
        "listen_key",
        move |ctx: &mut Ctx, options: Dynamic| -> Outcome<()> {
            let Some(map) = options.read_lock::<Map>() else {
                let seconds = want("listen_key", "seconds", &options, number(&options))?;
                return listen(&shared, ctx, seconds, false);
            };
            if let Some(other) = map
                .keys()
                .find(|key| !["seconds", "sticks"].contains(&key.as_str()))
            {
                return fail(format!("listen_key knows seconds and sticks, not {other}"));
            }
            let seconds = match map.get("seconds") {
                Some(value) => want("listen_key", "seconds", value, number(value))?,
                None => LISTEN,
            };
            let sticks = map.get("sticks").and_then(|value| value.as_bool().ok());
            listen(&shared, ctx, seconds, sticks.unwrap_or(false))
        },
    );
    let shared = cell.clone();
    engine.register_fn("stop_listening", move |_: &mut Ctx| -> Outcome<()> {
        with(&shared, |bindings, _| {
            bindings.end(None);
            Ok(())
        })
    });
}

fn devices(engine: &mut Engine, cell: &Cell) {
    for (name, kind) in [("key", 0), ("key_down", 1), ("key_up", 2)] {
        let shared = cell.clone();
        engine.register_fn(name, move |_: &mut Ctx, key: ImmutableString| -> bool {
            let key = crate::stage::key_name(&key);
            let devices = &mut lock(&shared).stage.devices;
            devices.escape_used |= key == "Escape";
            let set = match kind {
                0 => &devices.keys,
                1 => &devices.keys_down,
                _ => &devices.keys_up,
            };
            crate::stage::has_key(set, &key)
        });
    }
    bindings(engine, cell);
    // 0 the left button, 1 the right one, 2 the wheel.
    for (name, kind) in [("mouse_button", 0), ("mouse_down", 1), ("mouse_up", 2)] {
        let shared = cell.clone();
        engine.register_fn(name, move |_: &mut Ctx, button: INT| -> bool {
            let host = lock(&shared);
            let devices = &host.stage.devices;
            let set = match kind {
                0 => &devices.pointer.buttons,
                1 => &devices.pressed,
                _ => &devices.released,
            };
            usize::try_from(button)
                .ok()
                .and_then(|button| set.get(button))
                .copied()
                .unwrap_or(false)
        });
    }
    fn ray(host: &Host, at: Option<[f32; 2]>) -> Option<(Vec3, Vec3)> {
        let pointer = &host.stage.devices.pointer;
        pointer.ray(at.unwrap_or(pointer.position))
    }
    fn ray_map(ray: Option<(Vec3, Vec3)>) -> Dynamic {
        ray.map_or(Dynamic::UNIT, |(origin, direction)| {
            let mut map = Map::new();
            map.insert("origin".into(), Dynamic::from(origin));
            map.insert("direction".into(), Dynamic::from(direction));
            Dynamic::from(map)
        })
    }
    let shared = cell.clone();
    engine.register_fn("mouse_ray", move |_: &mut Ctx| {
        ray_map(ray(&lock(&shared), None))
    });
    let shared = cell.clone();
    engine.register_fn(
        "screen_ray",
        move |_: &mut Ctx, x: Dynamic, y: Dynamic| -> Outcome<Dynamic> {
            let x = want("screen_ray", "pixels", &x, number(&x))?;
            let y = want("screen_ray", "pixels", &y, number(&y))?;
            Ok(ray_map(ray(&lock(&shared), Some([x, y]))))
        },
    );
    // What is under the mouse: a raycast hit or ().
    fn mouse_hit(cell: &Cell, options: Option<Map>) -> Outcome<Dynamic> {
        let host = lock(cell);
        let Some((origin, direction)) = ray(&host, None) else {
            return Ok(Dynamic::UNIT);
        };
        host.raycast(None, origin, direction, 1000.0, options.as_ref())
    }
    let shared = cell.clone();
    engine.register_fn("mouse_hit", move |_: &mut Ctx| mouse_hit(&shared, None));
    let shared = cell.clone();
    engine.register_fn("mouse_hit", move |_: &mut Ctx, options: Map| {
        mouse_hit(&shared, Some(options))
    });
    // Where a point is on the screen: pixels, and z the distance ahead.
    let shared = cell.clone();
    engine.register_fn(
        "to_screen",
        move |_: &mut Ctx, point: Dynamic| -> Outcome<Dynamic> {
            let host = lock(&shared);
            let point = host.point("to_screen", &point)?;
            Ok(host
                .stage
                .devices
                .pointer
                .project(point)
                .map_or(Dynamic::UNIT, Dynamic::from))
        },
    );
}

fn hosting(engine: &mut Engine, cell: &Cell) {
    fn ask(cell: &Cell, request: HostRequest) {
        let mut host = lock(cell);
        if host.requests.len() < 16 {
            host.requests.push(request);
        }
    }
    let shared = cell.clone();
    engine.register_fn("group_volume", move |_: &mut Ctx, name: ImmutableString| {
        lock(&shared).stage.app.group_volume(&name)
    });
    let shared = cell.clone();
    engine.register_fn(
        "set_group_volume",
        move |_: &mut Ctx, name: ImmutableString, volume: Dynamic| -> Outcome<()> {
            lock(&shared).stage.app.set_group_volume(&name, &volume)
        },
    );
    let shared = cell.clone();
    engine.register_fn("quit", move |_: &mut Ctx| ask(&shared, HostRequest::Quit));
    let shared = cell.clone();
    engine.register_fn(
        "load_scene",
        move |_: &mut Ctx, path: ImmutableString| -> Outcome<()> {
            let path = path.trim();
            if path.is_empty()
                || path.len() > 256
                || path.contains(['\\', ':', '\0'])
                || path.starts_with('/')
                || path.split('/').any(|part| part == "..")
            {
                return fail(
                    "load_scene expects a scene file of the project, like \"Scenes/Level2\"",
                );
            }
            // Asked for on every tick it is still loaded once.
            if lock(&shared).loading.as_deref() != Some(path) {
                ask(&shared, HostRequest::LoadScene(path.to_owned()));
                lock(&shared).loading = Some(path.to_owned());
            }
            Ok(())
        },
    );
    let shared = cell.clone();
    engine.register_fn("shift_world", move |_: &mut Ctx, by: Vec3| -> Outcome<()> {
        lock(&shared).stage.shift_world(by)
    });
    let shared = cell.clone();
    engine.register_fn(
        "prepare_material",
        move |_: &mut Ctx, path: ImmutableString| -> Outcome<bool> {
            let path = Dynamic::from(path);
            match crate::script_host::file("prepare_material", &path)? {
                Some(path) if !path.is_empty() => {
                    crate::script_host::told(lock(&shared).stage.prepare_material(&path))
                }
                _ => fail("prepare_material expects a material, like \"Materials/Water.amat\""),
            }
        },
    );
    // Saves (Unity's PlayerPrefs).
    let shared = cell.clone();
    engine.register_fn(
        "save",
        move |_: &mut Ctx, key: ImmutableString, value: Dynamic| lock(&shared).save(&key, &value),
    );
    let shared = cell.clone();
    engine.register_fn("load", move |_: &mut Ctx, key: ImmutableString| {
        lock(&shared).load(&key, Dynamic::UNIT)
    });
    let shared = cell.clone();
    engine.register_fn(
        "load",
        move |_: &mut Ctx, key: ImmutableString, default: Dynamic| {
            lock(&shared).load(&key, default)
        },
    );
    let shared = cell.clone();
    engine.register_fn("has_save", move |_: &mut Ctx, key: ImmutableString| {
        lock(&shared).saves.values.contains_key(key.as_str())
    });
    let shared = cell.clone();
    engine.register_fn("delete_save", move |_: &mut Ctx, key: ImmutableString| {
        lock(&shared).saves.remove(key.as_str());
    });
    let shared = cell.clone();
    engine.register_fn("delete_all_saves", move |_: &mut Ctx| {
        lock(&shared).saves.clear();
    });
    // Console warnings and errors (`print` is a plain line).
    for (name, kind) in [("warn", LogKind::Warning), ("error", LogKind::Error)] {
        let shared = cell.clone();
        engine.register_fn(name, move |context: NativeCallContext, text: Dynamic| {
            let line = context.call_position().line().map(|line| line as u32);
            let log = lock(&shared).log.clone();
            log.push_as(kind, line, &text.to_string());
        });
    }
    // Lines over the Scene and Game views while testing.
    fn draw(
        cell: &Cell,
        [from, to]: [Dynamic; 2],
        tint: Option<Dynamic>,
        seconds: Option<Dynamic>,
        ray: bool,
    ) -> Outcome<()> {
        let mut host = lock(cell);
        let from = host.point("draw_line", &from)?;
        let to = if ray {
            from + want("draw_ray", "vec3(x, y, z)", &to, vector(&to))?
        } else {
            host.point("draw_line", &to)?
        };
        let tint = match tint {
            Some(tint) => {
                let [r, g, b, _] = want("draw_line", "a color", &tint, color(&tint))?;
                [r, g, b]
            }
            None => [1.0; 3],
        };
        let seconds = match seconds {
            Some(value) => want("draw_line", "seconds", &value, number(&value))?,
            None => 0.0,
        };
        host.line(from, to, tint, seconds);
        Ok(())
    }
    for (name, ray) in [("draw_line", false), ("draw_ray", true)] {
        let shared = cell.clone();
        engine.register_fn(name, move |_: &mut Ctx, from: Dynamic, to: Dynamic| {
            draw(&shared, [from, to], None, None, ray)
        });
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |_: &mut Ctx, from: Dynamic, to: Dynamic, color: Dynamic| {
                draw(&shared, [from, to], Some(color), None, ray)
            },
        );
        let shared = cell.clone();
        engine.register_fn(
            name,
            move |_: &mut Ctx, from: Dynamic, to: Dynamic, color: Dynamic, seconds: Dynamic| {
                draw(&shared, [from, to], Some(color), Some(seconds), ray)
            },
        );
    }
}

fn random(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn("random", move || lock(&shared).random.unit());
    let shared = cell.clone();
    engine.register_fn(
        "random",
        move |from: Dynamic, to: Dynamic| -> Outcome<FLOAT> {
            let from = want("random", "a number", &from, number(&from))?;
            let to = want("random", "a number", &to, number(&to))?;
            Ok(lock(&shared).random.range(from, to))
        },
    );
    // A whole number, both ends included.
    let shared = cell.clone();
    engine.register_fn("random_int", move |from: INT, to: INT| {
        lock(&shared).random.integer(from, to)
    });
    let shared = cell.clone();
    engine.register_fn("random_of", move |items: Array| -> Outcome<Dynamic> {
        if items.is_empty() {
            return fail("random_of: the list is empty");
        }
        let at = lock(&shared).random.integer(0, items.len() as INT - 1);
        Ok(items[at as usize].clone())
    });
    let shared = cell.clone();
    engine.register_fn("random_direction", move || lock(&shared).random.direction());
    let shared = cell.clone();
    engine.register_fn("random_in_sphere", move || {
        let random = &mut lock(&shared).random;
        random.direction() * random.unit().cbrt()
    });
    let shared = cell.clone();
    engine.register_fn("random_in_circle", move || {
        let random = &mut lock(&shared).random;
        let angle = random.range(0.0, std::f32::consts::TAU);
        let radius = random.unit().sqrt();
        Vec3::new(angle.cos() * radius, 0.0, angle.sin() * radius)
    });
    let shared = cell.clone();
    engine.register_fn("random_seed", move |seed: INT| {
        lock(&shared).random = crate::script_math::Random::new(seed as u64);
    });
}
