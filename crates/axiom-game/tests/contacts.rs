use axiom_game::{
    runtime::{movement_map, GameRuntime},
    Rules, FIXED_DT,
};
use axiom_physics::contacts::{ContactConfig, ContactPhase};
use axiom_scene::Scene;

#[test]
fn game_contacts_follow_fixed_steps_and_reset() {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let rules =
        serde_json::from_str::<Rules>(include_str!("../../../testdata/games/gate.json")).unwrap();
    let mut runtime = GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
        setup.enable_contacts(ContactConfig::default())
    })
    .unwrap();
    let player = runtime.game().entity_for_node(1).unwrap();
    let floor = runtime.game().entity_for_node(2).unwrap();
    assert_eq!(runtime.game().contacts().unwrap().tick(), None);
    runtime.advance(FIXED_DT).unwrap();
    let tracker = runtime.game().contacts().unwrap();
    assert_eq!(tracker.tick(), Some(1));
    assert!(tracker.events().iter().any(|event| {
        event.phase == ContactPhase::Begin
            && event.pair.contains(player)
            && event.pair.contains(floor)
    }));
    runtime.advance(FIXED_DT).unwrap();
    assert!(runtime
        .game()
        .contacts()
        .unwrap()
        .events()
        .iter()
        .any(|event| {
            event.phase == ContactPhase::Stay
                && event.pair.contains(player)
                && event.pair.contains(floor)
        }));
    runtime.reset().unwrap();
    assert_eq!(runtime.game().contacts().unwrap().tick(), None);
    assert!(runtime.game().contacts().unwrap().events().is_empty());
    runtime.advance(FIXED_DT).unwrap();
    assert!(runtime
        .game()
        .contacts()
        .unwrap()
        .events()
        .iter()
        .any(|event| {
            event.phase == ContactPhase::Begin
                && event.pair.contains(player)
                && event.pair.contains(floor)
        }));
    runtime.shutdown().unwrap();
}
