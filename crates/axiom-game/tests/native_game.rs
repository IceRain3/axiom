use axiom_core::{Phase, Plugin, PluginContext, Result};
use axiom_game::{
    native::{NativeLogic, NativeTick},
    runtime::GameRuntime,
    BodySpec, Game, Rules, FIXED_DT,
};
use axiom_input::{Action, ActionMap, Binding};
use axiom_physics::{Body3d, ColliderShape, CollisionFilter, BODY_COMPONENT};
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::json;

fn fixture() -> (Scene, Rules) {
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![Node {
            id: 21,
            name: "Test craft".into(),
            parent: None,
            transform: Transform {
                translation: [0.0, 20.0, 0.0],
                ..Default::default()
            },
            asset: None,
        }],
    })
    .unwrap();
    let rules = Rules::native(vec![BodySpec {
        collider: Default::default(),
        physics: Default::default(),
        node: 21,
        half_extents: [0.5; 3],
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic: true,
    }]);
    (scene, rules)
}

fn before(tick: &mut NativeTick<'_>) -> Result<()> {
    let id = tick.entity_for_node(21).unwrap();
    if tick.input().action("boost")?.pressed {
        tick.components_mut()
            .column_mut::<Body3d>(BODY_COMPONENT)?
            .get_mut(id)
            .unwrap()
            .apply_impulse([0.0, 8.0, 0.0])?;
    }
    Ok(())
}

fn after(tick: &mut NativeTick<'_>) -> Result<()> {
    let id = tick.entity_for_node(21).unwrap();
    let world_tick = tick.world().tick() as i64;
    *tick
        .components_mut()
        .column_mut::<i64>("last_tick")?
        .get_mut(id)
        .unwrap() = world_tick;
    Ok(())
}

struct Observer;
impl Plugin for Observer {
    fn name(&self) -> &'static str {
        "native_observer"
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &["game_runtime"]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(0_u64)?;
        context.on_phase(Phase::Fixed, |services, _| {
            let (game, count) = services.get_pair_mut::<Game, u64>().unwrap();
            *count = game.world().tick();
            Ok(())
        })
    }
}

fn host(scene: &Scene, rules: &Rules, version: u32) -> GameRuntime {
    let map = ActionMap {
        version: 1,
        actions: vec![Action {
            name: "boost".into(),
            bindings: vec![Binding {
                control: 10,
                scale: 1.0,
            }],
        }],
    };
    GameRuntime::with_plugins(
        scene,
        rules,
        map,
        |setup| {
            setup.register_component("last_tick", json!({"type":"integer"}), |_: &i64| Ok(()))?;
            setup.insert_component(21, "last_tick", 0_i64)?;
            setup.set_native_logic(NativeLogic {
                id: "craft",
                version,
                before: Some(before),
                after: Some(after),
            })
        },
        |engine| {
            engine.add(Observer)?;
            Ok(())
        },
    )
    .unwrap()
}

#[test]
fn native_playerless_game_uses_custom_actions_and_same_world() {
    let (scene, rules) = fixture();
    let mut runtime = host(&scene, &rules, 1);
    assert!(runtime.game().native_mode());
    assert_eq!(runtime.game().player_entity(), None);
    assert!(!runtime.game().won());
    runtime.set_control(10, 1.0).unwrap();
    runtime.advance(FIXED_DT).unwrap();
    let first = runtime.game().node_position(21).unwrap()[1];
    assert!(first > 20.0);
    runtime.advance(FIXED_DT).unwrap();
    let id = runtime.game().entity_for_node(21).unwrap();
    assert_eq!(
        runtime
            .game()
            .world()
            .get_component(id, "last_tick")
            .unwrap(),
        json!(2)
    );
    assert_eq!(runtime.engine().services().get::<u64>(), Some(&2));
    assert_eq!(runtime.game().render_objects().count(), 1);
    let bytes = runtime.encode_session().unwrap();
    let mut other = host(&scene, &rules, 2);
    assert!(other.restore_session(&bytes).is_err());
    other.shutdown().unwrap();
    runtime.reset().unwrap();
    assert_eq!(runtime.game().node_position(21).unwrap()[1], 20.0);
    runtime.restore_session(&bytes).unwrap();
    assert_eq!(runtime.encode_session().unwrap(), bytes);
    runtime.advance(FIXED_DT).unwrap();
    assert_eq!(runtime.game().world().tick(), 3);
    runtime.shutdown().unwrap();
}

#[test]
fn native_mode_without_custom_logic_can_run_empty_input_map() {
    let (scene, rules) = fixture();
    let mut runtime = GameRuntime::new(&scene, &rules, ActionMap::default()).unwrap();
    runtime.advance(FIXED_DT).unwrap();
    assert!(runtime.game().node_position(21).unwrap()[1] < 20.0);
    runtime.shutdown().unwrap();
}
