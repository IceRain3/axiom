//! Authoring rule replacement and bounded, isolated simulation probes.
use crate::live_scene::SceneState;
use axiom_core::{Error, PluginContext, Result, Services};
use axiom_game::{Game, Input, Rules};
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_TICKS: usize = 120;
const MAX_SEGMENTS: usize = 16;
const MAX_PROBE_BODIES: usize = 64;
const MAX_PROBE_NODES: usize = 512;

#[derive(Default)]
pub struct GameState {
    /// The desktop transfers its authored rules here for each request.
    pub rules: Option<Rules>,
    revision: u64,
    undo: Option<Option<Rules>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Guard {
    expected_scene_revision: u64,
    expected_rules_revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    expected_scene_revision: u64,
    expected_rules_revision: u64,
    rules: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    ticks: usize,
    #[serde(default)]
    left: bool,
    #[serde(default)]
    right: bool,
    #[serde(default)]
    forward: bool,
    #[serde(default)]
    backward: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Probe {
    expected_scene_revision: u64,
    expected_rules_revision: u64,
    segments: Vec<Segment>,
}

fn read(services: &Services) -> Result<(&SceneState, &GameState)> {
    let scene = services
        .get::<SceneState>()
        .ok_or_else(|| Error("missing scene state".into()))?;
    let game = services
        .get::<GameState>()
        .ok_or_else(|| Error("missing game state".into()))?;
    Ok((scene, game))
}

fn editor(scene: &SceneState) -> Result<&crate::Editor> {
    scene
        .editor
        .as_ref()
        .ok_or_else(|| Error("editor not attached".into()))
}

fn check(
    scene: &SceneState,
    game: &GameState,
    scene_revision: u64,
    rules_revision: u64,
) -> Result<()> {
    if !scene.editable {
        return Err(Error(
            "game authoring/probes unavailable in Play, animation preview or gizmo drag".into(),
        ));
    }
    if editor(scene)?.revision() != scene_revision || game.revision != rules_revision {
        return Err(Error("stale scene or rules revision; inspect again".into()));
    }
    Ok(())
}

fn observe(services: &Services) -> Result<Value> {
    let (scene, game) = read(services)?;
    Ok(json!({
        "scene_revision":editor(scene)?.revision(),
        "rules_revision":game.revision,
        "editable":scene.editable,
        "can_undo":scene.editable && game.undo.is_some(),
        "rules":game.rules
    }))
}

fn decode<T: serde::de::DeserializeOwned>(input: Value) -> Result<T> {
    serde_json::from_value(input).map_err(|e| Error(e.to_string()))
}

fn replace(services: &mut Services, request: Replace) -> Result<Value> {
    let candidate: Option<Rules> = decode(request.rules)?;
    let (scene, game) = read(services)?;
    check(
        scene,
        game,
        request.expected_scene_revision,
        request.expected_rules_revision,
    )?;
    if let Some(rules) = &candidate {
        Game::new(editor(scene)?.scene(), rules)?;
    }
    let next = game
        .revision
        .checked_add(1)
        .ok_or_else(|| Error("rules revision exhausted".into()))?;
    let game = services.get_mut::<GameState>().expect("checked state");
    game.undo = Some(std::mem::replace(&mut game.rules, candidate));
    game.revision = next;
    observe(services)
}

fn undo(services: &mut Services, request: Guard) -> Result<Value> {
    let (scene, game) = read(services)?;
    check(
        scene,
        game,
        request.expected_scene_revision,
        request.expected_rules_revision,
    )?;
    let previous = game
        .undo
        .as_ref()
        .ok_or_else(|| Error("no game rules edit to undo".into()))?;
    if let Some(rules) = previous {
        Game::new(editor(scene)?.scene(), rules)?;
    }
    let next = game
        .revision
        .checked_add(1)
        .ok_or_else(|| Error("rules revision exhausted".into()))?;
    let game = services.get_mut::<GameState>().expect("checked state");
    game.rules = game.undo.take().expect("checked undo");
    game.revision = next;
    observe(services)
}

fn probe(services: &Services, request: Probe) -> Result<Value> {
    let (scene, game) = read(services)?;
    check(
        scene,
        game,
        request.expected_scene_revision,
        request.expected_rules_revision,
    )?;
    let scene = editor(scene)?.scene();
    let rules = game
        .rules
        .as_ref()
        .ok_or_else(|| Error("no authored game rules".into()))?;
    if request.segments.is_empty()
        || request.segments.len() > MAX_SEGMENTS
        || request
            .segments
            .iter()
            .any(|segment| !(1..=MAX_TICKS).contains(&segment.ticks))
        || request
            .segments
            .iter()
            .map(|segment| segment.ticks)
            .sum::<usize>()
            > MAX_TICKS
        || rules.bodies.len() > MAX_PROBE_BODIES
        || scene.document().nodes.len() > MAX_PROBE_NODES
    {
        return Err(Error(
            "probe exceeds segment, tick, body or node limit".into(),
        ));
    }
    let mut simulation = Game::new(scene, rules)?;
    'segments: for segment in request.segments {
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
    let removed: Vec<_> = scene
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
    Ok(json!({
        "scene_revision":request.expected_scene_revision,
        "rules_revision":request.expected_rules_revision,
        "tick":simulation.world().tick(),
        "player_position":simulation.player_position(),
        "score":simulation.score(),
        "target":simulation.target(),
        "won":simulation.won(),
        "events":simulation.events(),
        "removed_nodes":removed
    }))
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

fn rules_schema() -> Value {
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
        "shape":{"enum":["box","sphere"]},"dynamic":{"type":"boolean"}}),
        &["node", "half_extents"],
    );
    let rules = object(
        json!({"version":{"enum":[1,2]},"player":id(),"bodies":{"type":"array","maxItems":256,"items":body},
        "pickups":{"type":"array","maxItems":4096,"items":id()},"script":{"anyOf":[program,{"type":"null"}]}}),
        &["version", "player", "bodies"],
    );
    json!({"anyOf":[rules,{"type":"null"}]})
}

pub(crate) fn register(context: &mut PluginContext) -> Result<()> {
    context.service(GameState::default())?;
    let revision = json!({"type":"integer","minimum":0});
    let rules = rules_schema();
    let status = object(
        json!({"scene_revision":revision,"rules_revision":revision,"editable":{"type":"boolean"},"can_undo":{"type":"boolean"},"rules":rules}),
        &[
            "scene_revision",
            "rules_revision",
            "editable",
            "can_undo",
            "rules",
        ],
    );
    context.read_command("game_rules", "Inspect authored game rules (null if none), scene revision and independent rules revision.", object(json!({}),&[]),status.clone(), |services,input| {
        if !input.as_object().is_some_and(|value| value.is_empty()) {
            return Err(Error("expected empty object".into()));
        }
        observe(services)
    })?;
    context.command("set_game_rules", "Replace complete game rules atomically after instantiating against the authored scene. Null disables the game. Both revisions required.",
        object(json!({"expected_scene_revision":revision,"expected_rules_revision":revision,"rules":rules}),&["expected_scene_revision","expected_rules_revision","rules"]),status.clone(),
        |services,input| replace(services,decode(input)?))?;
    context.command("undo_game_rules", "Restore previous rule definition if still valid against the current scene. Both revisions required.",
        object(json!({"expected_scene_revision":revision,"expected_rules_revision":revision}),&["expected_scene_revision","expected_rules_revision"]),status,
        |services,input| undo(services,decode(input)?))?;
    let segment = object(
        json!({"ticks":integer(1,MAX_TICKS as u64),"left":{"type":"boolean"},"right":{"type":"boolean"},"forward":{"type":"boolean"},"backward":{"type":"boolean"}}),
        &["ticks"],
    );
    context.read_command("test_game", "Run a fresh isolated game from the authored scene/rules, up to 120 ticks total, 16 input segments, 64 bodies and 512 nodes. Stops at victory. Does not mutate editor or Play state.",
        object(json!({"expected_scene_revision":revision,"expected_rules_revision":revision,"segments":{"type":"array","minItems":1,"maxItems":MAX_SEGMENTS,"items":segment}}),&["expected_scene_revision","expected_rules_revision","segments"]),
        json!({"type":"object","required":["scene_revision","rules_revision","tick","player_position","score","target","won","events","removed_nodes"]}),
        |services,input| probe(services,decode(input)?))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{live, Editor};
    use axiom_core::Engine;
    use axiom_scene::Scene;

    fn fixture() -> Engine {
        let mut engine = live::engine().unwrap();
        let scene = Scene::from_json(include_bytes!("../../../assets/scenes/gate.json")).unwrap();
        let state = engine.services_mut().get_mut::<SceneState>().unwrap();
        state.editor = Some(Editor::new(scene));
        state.editable = true;
        engine.services_mut().get_mut::<GameState>().unwrap().rules =
            Some(serde_json::from_str(include_str!("../../../assets/games/gate.json")).unwrap());
        engine
    }

    fn test_input(revision: u64) -> Value {
        json!({"expected_scene_revision":0,"expected_rules_revision":revision,"segments":[{"ticks":120,"right":true}]})
    }

    #[test]
    fn probe_gate_is_deterministic_and_read_only() {
        let engine = fixture();
        let before = engine.observe("live.game_rules", json!({})).unwrap();
        let result = engine.observe("live.test_game", test_input(0)).unwrap();
        assert_eq!(result["won"], true);
        assert_eq!(result["score"], 2);
        assert_eq!(result["removed_nodes"], json!([7, 8]));
        assert_eq!(
            result,
            engine.observe("live.test_game", test_input(0)).unwrap()
        );
        assert_eq!(
            before,
            engine.observe("live.game_rules", json!({})).unwrap()
        );
        assert_eq!(
            engine.observe("live.scene", json!({})).unwrap()["status"]["total"],
            9
        );
    }

    #[test]
    fn replace_rules_changes_outcome_and_undo_restores() {
        let mut engine = fixture();
        let mut rules = engine.observe("live.game_rules", json!({})).unwrap()["rules"].clone();
        rules["script"]["rules"][0]["actions"] =
            json!([{"type":"remove","node":8},{"type":"add_score","amount":1}]);
        let result = engine
            .invoke(
                "live.set_game_rules",
                json!({"expected_scene_revision":0,"expected_rules_revision":0,"rules":rules}),
            )
            .unwrap();
        assert_eq!(result["rules_revision"], 1);
        let blocked = engine.observe("live.test_game", test_input(1)).unwrap();
        assert_eq!(blocked["won"], false);
        assert_eq!(blocked["score"], 1);
        assert_eq!(blocked["removed_nodes"], json!([8]));
        assert!(engine.observe("live.test_game", test_input(0)).is_err());
        engine
            .invoke(
                "live.undo_game_rules",
                json!({"expected_scene_revision":0,"expected_rules_revision":1}),
            )
            .unwrap();
        assert_eq!(
            engine.observe("live.test_game", test_input(2)).unwrap()["won"],
            true
        );
    }

    #[test]
    fn invalid_rules_and_stale_scene_leave_state_unchanged() {
        let mut engine = fixture();
        let before = engine.observe("live.game_rules", json!({})).unwrap();
        let mut rules = before["rules"].clone();
        rules["player"] = json!(999);
        for input in [
            json!({"expected_scene_revision":0,"expected_rules_revision":0,"rules":rules}),
            json!({"expected_scene_revision":1,"expected_rules_revision":0,"rules":null}),
            json!({"expected_scene_revision":0,"expected_rules_revision":1,"rules":null}),
            json!({"expected_scene_revision":0,"expected_rules_revision":0}),
        ] {
            assert!(engine.invoke("live.set_game_rules", input).is_err());
            assert_eq!(
                before,
                engine.observe("live.game_rules", json!({})).unwrap()
            );
        }
        assert!(engine.observe("live.set_game_rules", json!({})).is_err());
    }

    #[test]
    fn clear_and_restore_rules_and_bound_probes() {
        let mut engine = fixture();
        assert!(engine.observe("live.test_game",json!({"expected_scene_revision":0,"expected_rules_revision":0,"segments":[{"ticks":121}]})).is_err());
        engine
            .invoke(
                "live.set_game_rules",
                json!({"expected_scene_revision":0,"expected_rules_revision":0,"rules":null}),
            )
            .unwrap();
        assert!(engine.observe("live.test_game", test_input(1)).is_err());
        engine
            .invoke(
                "live.undo_game_rules",
                json!({"expected_scene_revision":0,"expected_rules_revision":1}),
            )
            .unwrap();
        engine
            .services_mut()
            .get_mut::<SceneState>()
            .unwrap()
            .editable = false;
        assert!(engine.observe("live.test_game", test_input(2)).is_err());
        assert!(engine
            .invoke(
                "live.set_game_rules",
                json!({"expected_scene_revision":0,"expected_rules_revision":2,"rules":null})
            )
            .is_err());
        assert!(engine.observe("live.game_rules", json!({})).is_ok());
    }
}
