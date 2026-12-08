//! Native multi-column access through public APIs.
use axiom_runtime::{ComponentKind, Components, Entity, World};

fn fixture() -> (World, [u32; 4]) {
    let mut world = World::default();
    let ids = std::array::from_fn(|_| world.spawn("entity".into(), [0.0; 2], [0.0; 2]).unwrap());
    world.register_kind("health", ComponentKind::I64).unwrap();
    world.register_kind("damage", ComponentKind::I64).unwrap();
    world.register_kind("empty", ComponentKind::Bool).unwrap();
    for (id, health) in [(ids[0], 10), (ids[1], 20), (ids[2], 30)] {
        world.insert_component(id, "health", health as i64).unwrap();
    }
    for (id, damage) in [(ids[3], 9), (ids[2], 3), (ids[0], 1)] {
        world.insert_component(id, "damage", damage as i64).unwrap();
    }
    (world, ids)
}

#[test]
fn joins_match_ids_not_dense_slots_and_choose_smaller_column() {
    let (mut world, ids) = fixture();
    let observe = |world: &World| {
        let health = world.components().column::<i64>("health").unwrap();
        let damage = world.components().column::<i64>("damage").unwrap();
        let mut seen = Vec::new();
        health.for_each_join(damage, |id, h, d| seen.push((id, *h, *d)));
        seen
    };
    assert_eq!(observe(&world), vec![(ids[0], 10, 1), (ids[2], 30, 3)]);
    world.remove_component(ids[3], "damage").unwrap();
    assert_eq!(observe(&world), vec![(ids[0], 10, 1), (ids[2], 30, 3)]);
    world.despawn(ids[0]).unwrap();
    assert_eq!(observe(&world), vec![(ids[2], 30, 3)]);

    let empty = world.components().column::<bool>("empty").unwrap();
    let health = world.components().column::<i64>("health").unwrap();
    assert!(empty.is_empty());
    assert_eq!(health.len(), 2);
    health.for_each_join(empty, |_, _, _| panic!("empty intersection"));
    empty.for_each_join(health, |_, _, _| panic!("empty intersection"));
}

fn apply_damage(_: &[Entity], components: &mut Components, _: f64) {
    let (damage, health) = components
        .columns_read_write::<i64, i64>("damage", "health")
        .unwrap();
    damage.for_each_join_mut(health, |_, damage, health| *health -= *damage);
}

#[test]
fn native_system_join_and_rollback_preserve_state() {
    let (mut world, ids) = fixture();
    world.register_system("apply_damage", apply_damage).unwrap();
    let checkpoint = world.checkpoint().unwrap();
    world.step(2).unwrap();
    let health = world.components().column::<i64>("health").unwrap();
    assert_eq!(health.get(ids[0]), Some(&8));
    assert_eq!(health.get(ids[1]), Some(&20));
    assert_eq!(health.get(ids[2]), Some(&24));
    assert_eq!(health.get(ids[3]), None);
    world.rollback(checkpoint).unwrap();
    world.step(1).unwrap();
    assert_eq!(
        world
            .components()
            .column::<i64>("health")
            .unwrap()
            .get(ids[2]),
        Some(&27)
    );
}

#[test]
fn mutable_join_both_orders_and_invalid_access() {
    let (mut world, ids) = fixture();
    let components = world.components_mut();
    assert!(components
        .columns_mut::<i64, i64>("health", "health")
        .is_err());
    assert!(components
        .columns_mut::<i64, i64>("missing", "health")
        .is_err());
    assert!(components
        .columns_mut::<bool, i64>("health", "damage")
        .is_err());
    assert!(components
        .columns_read_write::<i64, bool>("health", "damage")
        .is_err());

    let (health, damage) = components
        .columns_mut::<i64, i64>("health", "damage")
        .unwrap();
    health.for_each_join_both_mut(damage, |_, h, d| {
        *h -= *d;
        *d = 0;
    });
    assert_eq!(health.get(ids[2]), Some(&27));
    assert_eq!(damage.get(ids[3]), Some(&9));
    world.remove_component(ids[1], "health").unwrap();
    let (damage, health) = world
        .components_mut()
        .columns_mut::<i64, i64>("damage", "health")
        .unwrap();
    damage.for_each_join_both_mut(health, |_, d, h| {
        *d += 1;
        *h += 1;
    });
    assert_eq!(damage.get(ids[0]), Some(&1));
    assert_eq!(health.get(ids[2]), Some(&28));
}
