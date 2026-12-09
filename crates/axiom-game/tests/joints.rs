use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_physics::joints::{DistanceJoint, DistanceSettings, DISTANCE_COMPONENT};
use axiom_scene::Scene;

#[test]
fn game_setup_installs_joint_in_reset_and_session_state() {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let rules: Rules =
        serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
    let mut runtime = GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
        setup.add_distance_joint(
            1,
            1,
            2,
            DistanceSettings {
                rest_length: 1.0,
                stiffness: 0.5,
                damping: 0.5,
            },
        )
    })
    .unwrap();
    let id = runtime.game().entity_for_node(1).unwrap();
    let original = *runtime
        .game()
        .world()
        .components()
        .column::<DistanceJoint>(DISTANCE_COMPONENT)
        .unwrap()
        .get(id)
        .unwrap();
    runtime.advance(FIXED_DT).unwrap();
    let bytes = runtime.encode_session().unwrap();
    runtime.reset().unwrap();
    runtime.restore_session(&bytes).unwrap();
    assert_eq!(
        runtime
            .game()
            .world()
            .components()
            .column::<DistanceJoint>(DISTANCE_COMPONENT)
            .unwrap()
            .get(id),
        Some(&original)
    );
    runtime.shutdown().unwrap();
}
