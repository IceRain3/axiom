# Native ECS queries (v0.43)

A native system may use the existing typed columns directly, or safely borrow a
pair of distinct registered columns without cloning values:

```rust
use axiom_runtime::{Components, Entity};

fn apply_damage(_: &[Entity], components: &mut Components, _: f64) {
    let (damage, health) = components
        .columns_read_write::<i64, i64>("damage", "health")
        .expect("registered component columns");
    damage.for_each_join_mut(health, |_, damage, health| {
        *health -= *damage;
    });
}
```

Register the two components before installing this native system. A registered
component's Rust type and name must match. Same-name mutable access is rejected,
including a read/write pair. Missing columns and mismatched types return errors
before any callback runs. The API borrows existing columns, so Rust prevents
structural changes while the borrow is active.

- `Column::for_each_join`: read both.
- `Column::for_each_join_mut`: read left, write right.
- `Column::for_each_join_both_mut`: write both.
- `Components::columns_mut` and `columns_read_write`: disjoint borrows.

All three joins iterate the smaller column (left on ties), look up by entity ID,
and visit only the intersection. The order follows dense storage, not sorted IDs;
swap removal and changing column sizes can change it. Do not rely on callback
order for gameplay semantics. No temporary entity list, component copies, JSON,
per-entity dynamic dispatch or join-owned heap allocation. Registry resolution
scans at most the existing 32 entries once. Hash lookup still occurs for each
candidate; callbacks may do their own allocation or other work. Native mutable
access is trusted and does not run JSON validators automatically.

Existing storage, reflected queries, system registration, fixed ticks and
checkpoints remain compatible. This is a two-column primitive, not an archetype
ECS, arbitrary query planner or parallel scheduler.

```powershell
cargo test -p axiom-runtime
cargo run -p axiom-runtime --release --example query_bench
```

Tests cover sparse and nonaligned dense columns, swap removal, despawn, empty
joins, disjoint mutable access, type mismatch, native system execution and
checkpoint rollback. Benchmark results must be measured on actual hardware.
