use axiom_animation::{Clip, Interpolation, Keyframe, Track};
use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_scene::Scene;

fn gate() -> (Scene, Rules) {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let rules = serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
    (scene, rules)
}

fn clip(scene: &Scene, node: u32) -> Clip {
    let transform = scene
        .document()
        .nodes
        .iter()
        .find(|n| n.id == node)
        .unwrap()
        .transform;
    let mut end = transform;
    end.translation[1] += 2.0;
    Clip {
        version: 1,
        name: "Lift".into(),
        duration: 1.0,
        tracks: vec![Track {
            node,
            interpolation: Interpolation::Linear,
            keys: vec![
                Keyframe {
                    time: 0.0,
                    transform,
                },
                Keyframe {
                    time: 1.0,
                    transform: end,
                },
            ],
        }],
    }
}

#[test]
fn game_pose_follows_fixed_ticks_pause_and_reset() {
    let (scene, rules) = gate();
    let base = scene.world_matrix(8).unwrap();
    let mut runtime = GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
        setup.set_animation(clip(&scene, 8))
    })
    .unwrap();
    runtime.advance(FIXED_DT).unwrap();
    let game = runtime.game();
    assert_eq!(game.animation().unwrap().time(), FIXED_DT as f32);
    let pos = game.node_position(8).unwrap();
    assert!(pos[1] > base.w_axis.y);
    let rendered = game
        .render_objects()
        .find(|object| object.node == 8)
        .unwrap();
    assert_eq!(rendered.matrix.w_axis.truncate().to_array(), pos);
    runtime.pause().unwrap();
    runtime.advance(1.0).unwrap();
    assert_eq!(runtime.game().node_position(8), Some(pos));
    runtime.reset().unwrap();
    assert_eq!(runtime.game().animation().unwrap().time(), 0.0);
    assert_eq!(
        runtime.game().node_position(8),
        Some(base.w_axis.truncate().to_array())
    );
    assert_eq!(scene.world_matrix(8).unwrap(), base);
    runtime.shutdown().unwrap();
}

#[test]
fn physics_body_tracks_are_rejected() {
    let (scene, rules) = gate();
    assert!(
        GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
            setup.set_animation(clip(&scene, rules.player))
        })
        .is_err()
    );
}
