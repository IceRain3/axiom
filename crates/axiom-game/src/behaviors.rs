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

fn engine() -> Engine {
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
        .disable_symbol("eval")
        .on_print(|_| {})
        .on_debug(|_, _, _| {});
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
}

impl Behaviors {
    pub(crate) fn new(scene: &Scene, sources: &[ScriptSource]) -> Result<Self> {
        if sources.len() > MAX_SCRIPTS {
            return Err(Error("too many script components".into()));
        }
        let engine = engine();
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
        })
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
                        Error(format!(
                            "{} (node {}): {error}",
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
