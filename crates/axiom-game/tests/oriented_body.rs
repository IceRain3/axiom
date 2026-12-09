use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_scene::Scene;

#[test]
fn enabled_body_rotation_is_rendered_and_reset() {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let rules: Rules =
        serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
    let mut runtime = GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
        setup.enable_body_rotation(rules.player, [0.0, 1.0, 0.0])
    })
    .unwrap();
    let matrix = |runtime: &GameRuntime| {
        runtime
            .game()
            .render_objects()
            .find(|object| object.node == rules.player)
            .unwrap()
            .matrix
    };
    let initial = matrix(&runtime);
    runtime.advance(FIXED_DT).unwrap();
    assert_ne!(matrix(&runtime).x_axis, initial.x_axis);
    runtime.reset().unwrap();
    assert_eq!(matrix(&runtime), initial);
    runtime.shutdown().unwrap();
}
