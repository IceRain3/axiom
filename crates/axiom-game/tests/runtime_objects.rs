use axiom_core::Result;
use axiom_game::{
    native::{NativeLogic, NativeTick, RuntimeVisual, SpawnSpec, RUNTIME_VISUAL},
    runtime::GameRuntime,
    Game, Rules, FIXED_DT,
};
use axiom_input::{Action, ActionMap, Binding};
use axiom_physics::Body3d;
use axiom_scene::{Document, Scene, Transform};
use serde_json::{json, Value};

fn visual() -> RuntimeVisual {
    RuntimeVisual {
        asset: Some("demo-alt.json".into()),
        transform: Transform::default(),
        tint: [1.0; 4],
    }
}

fn before(tick: &mut NativeTick<'_>) -> Result<()> {
    if tick.input().action("spawn")?.pressed {
        let entity = tick.spawn(SpawnSpec {
            name: "Ball".into(),
            visual: visual(),
            body: Some(Body3d::dynamic_sphere([0.0, 5.0, 0.0], 0.2)),
        })?;
        tick.insert_component(entity, "lifetime", 7_i64)?;
    }
    if tick.input().action("remove")?.pressed {
        let id = tick
            .world()
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?
            .iter()
            .next()
            .map(|(id, _)| id);
        if let Some(id) = id {
            tick.despawn(id)?;
        }
    }
    Ok(())
}

fn host() -> GameRuntime {
    let scene = Scene::new(Document::default()).unwrap();
    let map = ActionMap {
        version: 1,
        actions: vec![
            Action {
                name: "spawn".into(),
                bindings: vec![Binding {
                    control: 0,
                    scale: 1.0,
                }],
            },
            Action {
                name: "remove".into(),
                bindings: vec![Binding {
                    control: 1,
                    scale: 1.0,
                }],
            },
        ],
    };
    GameRuntime::with_setup(&scene, &Rules::native(vec![]), map, |setup| {
        setup.allow_spawn_asset("demo-alt.json")?;
        assert!(setup.allow_spawn_asset("../invalid").is_err());
        setup.register_component("lifetime", json!({"type":"integer"}), |_: &i64| Ok(()))?;
        setup.set_native_logic(NativeLogic {
            id: "spawner",
            version: 1,
            before: Some(before),
            after: None,
        })
    })
    .unwrap()
}

fn press(runtime: &mut GameRuntime, control: u16) {
    runtime.set_control(control, 1.0).unwrap();
    runtime.set_control(control, 0.0).unwrap();
    runtime.advance(FIXED_DT).unwrap();
}

#[test]
fn runtime_objects_render_save_load_despawn_and_reset() {
    let mut runtime = host();
    assert_eq!(
        runtime.game().asset_paths().collect::<Vec<_>>(),
        ["demo-alt.json"]
    );
    press(&mut runtime, 0);
    let entity = runtime.game().render_objects().next().unwrap().entity;
    let object = runtime.game().render_objects().next().unwrap();
    assert_eq!(object.node, 0);
    assert_eq!(object.asset, Some("demo-alt.json"));
    assert!(object.matrix.w_axis.y < 5.0);
    assert_eq!(
        runtime
            .game()
            .world()
            .get_component(entity, "lifetime")
            .unwrap(),
        json!(7)
    );
    let bytes = runtime.encode_session().unwrap();
    let mut fresh = host();
    fresh.restore_session(&bytes).unwrap();
    assert_eq!(fresh.encode_session().unwrap(), bytes);
    press(&mut fresh, 1);
    assert!(fresh.game().world().get(entity).is_err());
    press(&mut fresh, 0);
    assert!(fresh.game().render_objects().next().unwrap().entity > entity);
    fresh.reset().unwrap();
    assert_eq!(fresh.game().render_objects().count(), 0);
    press(&mut fresh, 0);
    assert!(fresh.game().render_objects().next().unwrap().entity > entity);
    runtime.shutdown().unwrap();
    fresh.shutdown().unwrap();
}

#[test]
fn saved_runtime_visual_asset_must_be_declared() {
    let mut runtime = host();
    press(&mut runtime, 0);
    let bytes = runtime.encode_session().unwrap();
    let mut saved: Value = serde_json::from_slice(&bytes).unwrap();
    let columns = saved["world"]["columns"].as_array_mut().unwrap();
    let visual = columns
        .iter_mut()
        .find(|column| column["name"] == RUNTIME_VISUAL)
        .unwrap();
    visual["values"][0][1]["asset"] = json!("unknown.json");
    assert!(runtime
        .restore_session(&serde_json::to_vec(&saved).unwrap())
        .is_err());
    assert_eq!(runtime.encode_session().unwrap(), bytes);
    runtime.shutdown().unwrap();
}

#[test]
fn export_refuses_cross_contract_invalid_visual_data() {
    fn invalid_visual(tick: &mut NativeTick<'_>) -> Result<()> {
        let id = tick.spawn(SpawnSpec {
            name: "Object".into(),
            visual: visual(),
            body: None,
        })?;
        tick.components_mut()
            .column_mut::<RuntimeVisual>(RUNTIME_VISUAL)?
            .get_mut(id)
            .unwrap()
            .asset = Some("undeclared.json".into());
        Ok(())
    }
    let scene = Scene::new(Document::default()).unwrap();
    let mut runtime = GameRuntime::with_setup(
        &scene,
        &Rules::native(vec![]),
        ActionMap::default(),
        |setup| {
            setup.allow_spawn_asset("demo-alt.json")?;
            setup.set_native_logic(NativeLogic {
                id: "invalid_visual",
                version: 1,
                before: Some(invalid_visual),
                after: None,
            })
        },
    )
    .unwrap();
    runtime.advance(FIXED_DT).unwrap();
    assert!(runtime.encode_session().is_err());
    runtime.reset().unwrap();
    assert!(runtime.encode_session().is_ok());
    runtime.shutdown().unwrap();
}

/// Native code may create as many different things as there is memory for.
#[test]
fn many_different_assets_can_be_spawned() {
    let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
    let game = Game::with_setup(&scene, &Rules::native(vec![]), |setup| {
        for at in 0..200 {
            setup.allow_spawn_asset(&format!("models/part-{at}.json"))?;
        }
        Ok(())
    })
    .unwrap();
    assert!(game.asset_paths().count() >= 200);
}
