//! Bounded file-backed Rhai behaviors. No host filesystem, network or process APIs.
use super::Object;
use axiom_animation::RuntimePose;
use axiom_core::{Error, Result};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use axiom_scene::Scene;
use glam::{Mat4, Vec2, Vec3};
use rhai::{Array, CallFnOptions, Dynamic, Engine, ImmutableString, Map, Scope, AST, INT};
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

fn compile(engine: &Engine, source: &str) -> Result<(AST, bool)> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error("script exceeds source byte limit".into()));
    }
    let mut ast = engine
        .compile(source)
        .map_err(|error| Error(error.to_string()))?;
    let has_update = ast
        .iter_functions()
        .any(|f| f.name == "update" && f.params.len() == 1);
    let has_start = ast
        .iter_functions()
        .any(|f| f.name == "start" && f.params.len() == 1);
    if !has_update {
        return Err(Error("script requires fn update(ctx) returning ctx".into()));
    }
    ast.clear_statements();
    Ok((ast, has_start))
}

pub fn validate_source(source: &str) -> Result<()> {
    compile(&engine(), source).map(|_| ())
}

struct Instance {
    node: u32,
    path: String,
    ast: AST,
    has_start: bool,
    started: bool,
    authored: Mat4,
    pose: Mat4,
    yaw: f32,
    state: Map,
}

pub(crate) struct Behaviors {
    engine: Engine,
    instances: Vec<Instance>,
    shared: Map,
    log: LogSink,
}

impl Behaviors {
    pub(crate) fn new(scene: &Scene, sources: &[ScriptSource]) -> Result<Self> {
        if sources.len() > MAX_SCRIPTS {
            return Err(Error("too many script components".into()));
        }
        let log = LogSink::default();
        let engine = engine_with(Some(log.clone()));
        let mut instances = Vec::new();
        for source in sources {
            if scene
                .document()
                .nodes
                .iter()
                .any(|node| node.parent == Some(source.node))
                || instances
                    .iter()
                    .any(|instance: &Instance| instance.node == source.node)
            {
                return Err(Error("script requires a unique leaf node".into()));
            }
            let authored = scene.world_matrix(source.node)?;
            let (ast, has_start) = compile(&engine, &source.source)
                .map_err(|error| Error(format!("{}: {error}", source.path)))?;
            instances.push(Instance {
                node: source.node,
                path: source.path.clone(),
                ast,
                has_start,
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
        })
    }

    /// Script output since the last call.
    pub(crate) fn drain_logs(&self) -> Vec<ScriptLog> {
        self.log.drain()
    }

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
    ) -> Result<()> {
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
            ctx.insert("nodes".into(), Dynamic::from(positions.clone()));
            ctx.insert("state".into(), Dynamic::from(instance.state.clone()));
            ctx.insert("globals".into(), Dynamic::from(self.shared.clone()));
            let call = |name, ctx: Map| -> Result<Map> {
                self.engine
                    .call_fn_with_options(
                        CallFnOptions::new().eval_ast(false),
                        &mut Scope::new(),
                        &instance.ast,
                        name,
                        (ctx,),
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
            };
            if !instance.started && instance.has_start {
                ctx = call("start", ctx)?;
            }
            ctx = call("update", ctx)?;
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
            if destroy {
                world.despawn(object.entity)?;
            }
        }
        Ok(())
    }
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
