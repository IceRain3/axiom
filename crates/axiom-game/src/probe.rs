//! Headless, bounded verification of authored game behavior.
use crate::{script::Event, Game, Input, Rules};
use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_scene::Scene;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MAX_TICKS: usize = 120;
pub const MAX_SEGMENTS: usize = 16;
pub const MAX_PROBE_BODIES: usize = 64;
pub const MAX_PROBE_NODES: usize = 512;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub ticks: usize,
    #[serde(default)]
    pub left: bool,
    #[serde(default)]
    pub right: bool,
    #[serde(default)]
    pub forward: bool,
    #[serde(default)]
    pub backward: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub tick: u64,
    pub player_position: [f32; 3],
    pub score: usize,
    pub target: usize,
    pub won: bool,
    pub events: Vec<Event>,
    pub removed_nodes: Vec<u32>,
}

/// Runs a separate native Game without mutating the scene or rules.
/// Intended for authoring checks, not a frame-critical callback.
pub fn run(scene: &Scene, rules: &Rules, segments: &[Segment]) -> Result<Report> {
    if segments.is_empty()
        || segments.len() > MAX_SEGMENTS
        || segments
            .iter()
            .any(|segment| !(1..=MAX_TICKS).contains(&segment.ticks))
        || segments.iter().map(|segment| segment.ticks).sum::<usize>() > MAX_TICKS
        || rules.bodies.len() > MAX_PROBE_BODIES
        || scene.document().nodes.len() > MAX_PROBE_NODES
    {
        return Err(Error(
            "probe exceeds segment, tick, body or node limit".into(),
        ));
    }
    let mut simulation = Game::new(scene, rules)?;
    'segments: for segment in segments {
        for _ in 0..segment.ticks {
            simulation.step(Input {
                left: segment.left,
                right: segment.right,
                forward: segment.forward,
                backward: segment.backward,
            })?;
            if simulation.won() {
                break 'segments;
            }
        }
    }
    let removed_nodes = scene
        .document()
        .nodes
        .iter()
        .filter(|node| {
            simulation
                .entity_for_node(node.id)
                .is_some_and(|id| simulation.world().get(id).is_err())
        })
        .map(|node| node.id)
        .collect();
    Ok(Report {
        tick: simulation.world().tick(),
        player_position: simulation.player_position(),
        score: simulation.score(),
        target: simulation.target(),
        won: simulation.won(),
        events: simulation.events().to_vec(),
        removed_nodes,
    })
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type":"object","additionalProperties":false,"properties":properties,"required":required})
}

fn id() -> Value {
    json!({"type":"integer","minimum":1,"maximum":u32::MAX})
}

fn integer(min: u64, max: u64) -> Value {
    json!({"type":"integer","minimum":min,"maximum":max})
}

pub fn rules_schema() -> Value {
    let trigger = json!({"oneOf":[
        object(json!({"type":{"const":"near"},"a":id(),"b":id(),"radius":{"type":"number","minimum":0.05,"maximum":100}}),&["type","a","b","radius"]),
        object(json!({"type":{"const":"after_ticks"},"ticks":integer(1,216000)}),&["type","ticks"])
    ]});
    let action = json!({"oneOf":[
        object(json!({"type":{"const":"remove"},"node":id()}),&["type","node"]),
        object(json!({"type":{"const":"add_score"},"amount":integer(1,100000)}),&["type","amount"]),
        object(json!({"type":{"const":"win"}}),&["type"])
    ]});
    let rule = object(
        json!({"name":{"type":"string","minLength":1,"maxLength":64},"when":trigger,
        "min_score":integer(0,100000),"actions":{"type":"array","maxItems":16,"items":action}}),
        &["name", "when", "actions"],
    );
    let program = object(
        json!({"target":integer(1,100000),"rules":{"type":"array","minItems":1,"maxItems":128,"items":rule}}),
        &["target", "rules"],
    );
    let body = object(
        json!({"node":id(),"half_extents":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":0.005,"maximum":500}},
        "shape":{"enum":["box","sphere"]},"collision":axiom_physics::CollisionFilter::schema(),"dynamic":{"type":"boolean"}}),
        &["node", "half_extents"],
    );
    object(
        json!({"version":{"enum":[1,2,3]},"player":integer(0,u32::MAX as u64),"bodies":{"type":"array","maxItems":256,"items":body},
        "pickups":{"type":"array","maxItems":4096,"items":id()},"script":{"anyOf":[program,{"type":"null"}]}}),
        &["version", "player", "bodies"],
    )
}

pub fn segments_schema() -> Value {
    let segment = object(
        json!({"ticks":integer(1,MAX_TICKS as u64),"left":{"type":"boolean"},"right":{"type":"boolean"},"forward":{"type":"boolean"},"backward":{"type":"boolean"}}),
        &["ticks"],
    );
    json!({"type":"array","minItems":1,"maxItems":MAX_SEGMENTS,"items":segment})
}

pub fn report_schema() -> Value {
    object(
        json!({
            "tick":integer(0,MAX_TICKS as u64),
            "player_position":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}},
            "score":{"type":"integer","minimum":0},
            "target":{"type":"integer","minimum":0},
            "won":{"type":"boolean"},
            "events":{"type":"array","maxItems":128,"items":object(json!({"tick":integer(1,MAX_TICKS as u64),"rule":{"type":"string"},"score":{"type":"integer","minimum":0},"won":{"type":"boolean"}}),&["tick","rule","score","won"])},
            "removed_nodes":{"type":"array","maxItems":MAX_PROBE_NODES,"items":id()}
        }),
        &[
            "tick",
            "player_position",
            "score",
            "target",
            "won",
            "events",
            "removed_nodes",
        ],
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    rules: Rules,
    segments: Vec<Segment>,
}

/// Headless adapter over the native API. Uses the current Scene service and
/// a caller-supplied rule definition; never stores a second authoring world.
pub struct GameProbePlugin;

impl Plugin for GameProbePlugin {
    fn name(&self) -> &'static str {
        "game"
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &["scene"]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.read_command(
            "probe",
            "Run a fresh isolated game against the current scene and supplied rules. Bounded to 120 ticks, 16 input segments, 64 bodies and 512 nodes.",
            object(json!({"rules":rules_schema(),"segments":segments_schema()}),&["rules","segments"]),
            report_schema(),
            |services,input| {
                let request: Request = serde_json::from_value(input).map_err(|error| Error(error.to_string()))?;
                let scene = services.get::<Scene>().ok_or_else(|| Error("missing scene".into()))?;
                Ok(json!(run(scene,&request.rules,&request.segments)?))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_core::Engine;
    use axiom_scene::ScenePlugin;

    fn fixture() -> (Scene, Rules) {
        (
            Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap(),
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap(),
        )
    }

    fn right() -> Segment {
        Segment {
            ticks: 120,
            left: false,
            right: true,
            forward: false,
            backward: false,
        }
    }

    #[test]
    fn native_probe_matches_gate_and_preserves_input() {
        let (scene, rules) = fixture();
        let initial = scene.document().clone();
        let result = run(&scene, &rules, &[right()]).unwrap();
        assert_eq!(result.tick, 83);
        assert!(result.won);
        assert_eq!(result.score, 2);
        assert_eq!(result.removed_nodes, vec![7, 8]);
        assert_eq!(result.events.len(), 3);
        assert_eq!(result, run(&scene, &rules, &[right()]).unwrap());
        assert_eq!(scene.document(), &initial);
    }

    #[test]
    fn native_probe_rejects_excessive_or_empty_work() {
        let (scene, rules) = fixture();
        assert!(run(&scene, &rules, &[]).is_err());
        assert!(run(&scene, &rules, &[right(), right()]).is_err());
        assert!(run(
            &scene,
            &rules,
            &[Segment {
                ticks: usize::MAX,
                ..right()
            }]
        )
        .is_err());
        assert!(run(
            &scene,
            &rules,
            &[Segment {
                ticks: 0,
                ..right()
            }]
        )
        .is_err());
    }

    #[test]
    fn plugin_requires_scene_and_matches_native_result() {
        let (scene, rules) = fixture();
        let mut engine = Engine::new();
        assert!(engine.add(GameProbePlugin).is_err());
        engine
            .add(ScenePlugin)
            .unwrap()
            .add(GameProbePlugin)
            .unwrap();
        engine
            .invoke("scene.replace", json!(scene.document()))
            .unwrap();
        let before = engine.observe("scene.export", json!({})).unwrap();
        let result = engine
            .observe("game.probe", json!({"rules":rules,"segments":[right()]}))
            .unwrap();
        assert_eq!(result, json!(run(&scene, &rules, &[right()]).unwrap()));
        assert_eq!(before, engine.observe("scene.export", json!({})).unwrap());
        assert!(engine
            .observe("game.probe", json!({"rules":null,"segments":[right()]}))
            .is_err());
    }
}
