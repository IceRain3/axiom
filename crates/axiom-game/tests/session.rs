use axiom_animation::{Clip, Interpolation, Keyframe, Track};
use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_physics::contacts::ContactConfig;
use axiom_scene::Scene;
use serde_json::{json, Value};

fn fixture() -> (Scene, Rules) {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let rules = serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
    (scene, rules)
}

fn runtime(scene: &Scene, rules: &Rules) -> GameRuntime {
    let transform = scene
        .document()
        .nodes
        .iter()
        .find(|node| node.id == 8)
        .unwrap()
        .transform;
    GameRuntime::with_setup(scene, rules, movement_map(), |setup| {
        setup.enable_contacts(ContactConfig::default())?;
        setup.register_component("health", json!({"type":"integer"}), |_: &i64| Ok(()))?;
        setup.insert_component(rules.player, "health", 100_i64)?;
        setup.set_animation(Clip {
            version: 1,
            name: "Key".into(),
            duration: 2.0,
            tracks: vec![Track {
                node: 8,
                interpolation: Interpolation::Linear,
                keys: vec![
                    Keyframe {
                        time: 0.0,
                        transform,
                    },
                    Keyframe {
                        time: 2.0,
                        transform,
                    },
                ],
            }],
        })
    })
    .unwrap()
}

fn advance(runtime: &mut GameRuntime, ticks: usize) {
    runtime.set_control(1, 1.0).unwrap();
    for _ in 0..ticks {
        runtime.advance(FIXED_DT).unwrap();
    }
}

#[test]
fn loaded_session_continues_and_retains_authored_reset() {
    let (scene, rules) = fixture();
    let mut source = runtime(&scene, &rules);
    advance(&mut source, 20);
    assert_eq!(source.game().score(), 1);
    let bytes = source.encode_session().unwrap();
    let mut restored = runtime(&scene, &rules);
    restored.set_control(1, 1.0).unwrap();
    restored.advance(FIXED_DT * 0.5).unwrap();
    restored.restore_session(&bytes).unwrap();
    assert_eq!(restored.encode_session().unwrap(), bytes);
    assert_eq!(restored.input().control(1).unwrap(), 0.0);
    assert_eq!(restored.advance(FIXED_DT * 0.5).unwrap().fixed_steps, 0);
    assert_eq!(restored.game().contacts().unwrap().tick(), Some(20));
    assert!(restored.game().contacts().unwrap().events().is_empty());
    assert_eq!(restored.game().reset_epoch(), 1);
    advance(&mut source, 100);
    advance(&mut restored, 100);
    assert!(restored.game().won());
    assert_eq!(
        source.encode_session().unwrap(),
        restored.encode_session().unwrap()
    );
    restored.reset().unwrap();
    assert_eq!(restored.game().world().tick(), 0);
    assert_eq!(restored.game().score(), 0);
    assert_eq!(restored.game().animation().unwrap().time(), 0.0);
    assert_eq!(restored.game().reset_epoch(), 2);
    assert_eq!(restored.game().events().len(), 0);
    source.shutdown().unwrap();
    restored.shutdown().unwrap();
}

#[test]
fn invalid_session_preserves_live_state_and_pause() {
    let (scene, rules) = fixture();
    let mut runtime = runtime(&scene, &rules);
    advance(&mut runtime, 20);
    runtime.pause().unwrap();
    let bytes = runtime.encode_session().unwrap();
    let state: Value = serde_json::from_slice(&bytes).unwrap();
    for field in ["version", "definition", "event", "animation", "entity"] {
        let mut bad = state.clone();
        match field {
            "version" => bad["version"] = json!(2),
            "definition" => bad["definition"]["rules"]["player"] = json!(99),
            "event" => bad["events"][0]["score"] = json!(100),
            "animation" => bad["animation_time"] = json!(999),
            "entity" => bad["world"]["entities"][0]["id"] = json!(999),
            _ => unreachable!(),
        }
        assert!(runtime
            .restore_session(&serde_json::to_vec(&bad).unwrap())
            .is_err());
        assert_eq!(runtime.encode_session().unwrap(), bytes);
        assert_eq!(runtime.game().reset_epoch(), 0);
    }
    runtime.restore_session(&bytes).unwrap();
    assert_eq!(runtime.state(), axiom_core::ApplicationState::Paused);
    runtime.shutdown().unwrap();
}

#[cfg(feature = "audio")]
#[test]
fn load_does_not_replay_already_consumed_game_cues() {
    use axiom_game::audio::AudioDefinition;
    use std::path::Path;
    let (scene, rules) = fixture();
    let mut runtime = runtime(&scene, &rules);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let definition = AudioDefinition::load(&root.join("audio/gate.json")).unwrap();
    let mut audio = definition.headless(&root, runtime.game()).unwrap();
    audio.sync(runtime.game()).unwrap();
    advance(&mut runtime, 20);
    assert_eq!(audio.sync(runtime.game()).unwrap().played_cues, 1);
    let bytes = runtime.encode_session().unwrap();
    runtime.restore_session(&bytes).unwrap();
    assert_eq!(audio.sync(runtime.game()).unwrap().played_cues, 0);
    let mut fresh_audio = definition.headless(&root, runtime.game()).unwrap();
    assert_eq!(fresh_audio.sync(runtime.game()).unwrap().played_cues, 0);
    advance(&mut runtime, 100);
    assert_eq!(audio.sync(runtime.game()).unwrap().played_cues, 1);
    runtime.shutdown().unwrap();
}
