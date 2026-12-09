use axiom_game::{Game, Input, Rules};
use axiom_physics::{Body3d, BODY_COMPONENT};
use axiom_scene::Scene;

#[test]
fn game_rules_apply_collision_membership_and_masks() {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let mut rules: Rules =
        serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
    let gate = rules.bodies.iter_mut().find(|spec| spec.node == 7).unwrap();
    gate.collision.layers = 2;
    gate.collision.mask = 0;
    let mut game = Game::new(&scene, &rules).unwrap();
    let id = game.entity_for_node(7).unwrap();
    let body = game
        .world()
        .components()
        .column::<Body3d>(BODY_COMPONENT)
        .unwrap()
        .get(id)
        .unwrap();
    assert_eq!(body.collision.layers, 2);
    assert_eq!(body.collision.mask, 0);
    game.step(Input::default()).unwrap();
    game.reset().unwrap();
    assert_eq!(
        game.world()
            .components()
            .column::<Body3d>(BODY_COMPONENT)
            .unwrap()
            .get(id)
            .unwrap()
            .collision
            .mask,
        0
    );
    rules.bodies[0].collision.layers = 0;
    assert!(Game::new(&scene, &rules).is_err());
}
