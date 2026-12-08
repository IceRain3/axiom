use axiom_runtime::{ComponentKind, Components, Entity, SystemSpec, World};

fn set(_: &[Entity], components: &mut Components, _: f64) {
    for value in components
        .column_mut::<i64>("counter")
        .unwrap()
        .values_mut()
    {
        *value = 2;
    }
}

fn double(_: &[Entity], components: &mut Components, _: f64) {
    for value in components
        .column_mut::<i64>("counter")
        .unwrap()
        .values_mut()
    {
        *value *= 2;
    }
}

fn add(_: &[Entity], components: &mut Components, _: f64) {
    for value in components
        .column_mut::<i64>("counter")
        .unwrap()
        .values_mut()
    {
        *value += 1;
    }
}

#[test]
fn ordered_batch_runs_before_and_after_existing_systems() {
    let mut world = World::default();
    let id = world.spawn("entity".into(), [0.0; 2], [0.0; 2]).unwrap();
    world.register_kind("counter", ComponentKind::I64).unwrap();
    world.insert_component(id, "counter", 0_i64).unwrap();
    world.register_system("double", double).unwrap();
    world
        .register_systems(&[
            SystemSpec {
                name: "add",
                after: &["double"],
                before: &[],
                run: add,
            },
            SystemSpec {
                name: "set",
                after: &["movement"],
                before: &["double", "add"],
                run: set,
            },
        ])
        .unwrap();
    assert_eq!(world.system_names(), ["movement", "set", "double", "add"]);
    let checkpoint = world.checkpoint().unwrap();
    world.step(1).unwrap();
    assert_eq!(
        world.get_component(id, "counter").unwrap(),
        serde_json::json!(5)
    );
    world.register_system("extra", add).unwrap();
    world.rollback(checkpoint).unwrap();
    assert_eq!(world.system_names(), ["movement", "set", "double", "add"]);
    world.step(1).unwrap();
    assert_eq!(
        world.get_component(id, "counter").unwrap(),
        serde_json::json!(5)
    );
}

#[test]
fn invalid_batches_do_not_change_schedule() {
    let mut world = World::default();
    world.register_system("existing", add).unwrap();
    for spec in [
        SystemSpec {
            name: "missing",
            after: &["unknown"],
            before: &[],
            run: add,
        },
        SystemSpec {
            name: "too_early",
            after: &[],
            before: &["movement"],
            run: add,
        },
        SystemSpec {
            name: "cycle",
            after: &["existing"],
            before: &["existing"],
            run: add,
        },
        SystemSpec {
            name: "existing",
            after: &[],
            before: &[],
            run: add,
        },
    ] {
        assert!(world.register_systems(&[spec]).is_err());
        assert_eq!(world.system_names(), ["movement", "existing"]);
    }
    assert!(world
        .register_systems(&[
            SystemSpec {
                name: "first",
                after: &["second"],
                before: &[],
                run: add,
            },
            SystemSpec {
                name: "second",
                after: &["first"],
                before: &[],
                run: add,
            },
        ])
        .is_err());
    assert_eq!(world.system_names(), ["movement", "existing"]);
}
