//! Compare a dense-column scan with an intersection driven by the smaller column.
use axiom_runtime::{ComponentKind, World};
use std::hint::black_box;
use std::time::Instant;

fn main() -> axiom_core::Result<()> {
    println!("entities,damage_stride,matches,scan_us,join_us");
    for count in [1_000, 10_000, 100_000] {
        for stride in [1, 10, 100] {
            let mut world = World::default();
            world.register_kind("health", ComponentKind::I64)?;
            world.register_kind("damage", ComponentKind::I64)?;
            for index in 0..count {
                let id = world.spawn("entity".into(), [0.0; 2], [0.0; 2])?;
                world.insert_component(id, "health", 100_i64)?;
                if index % stride == 0 {
                    world.insert_component(id, "damage", 1_i64)?;
                }
            }
            let health = world.components().column::<i64>("health")?;
            let damage = world.components().column::<i64>("damage")?;
            let scan = || {
                let mut sum = 0;
                for (id, h) in health.iter() {
                    if let Some(d) = damage.get(id) {
                        sum += h - d;
                    }
                }
                black_box(sum)
            };
            let join = || {
                let mut sum = 0;
                health.for_each_join(damage, |_, h, d| sum += h - d);
                black_box(sum)
            };
            assert_eq!(scan(), join());
            for _ in 0..10 {
                black_box(scan());
                black_box(join());
            }
            let iterations = 100;
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(scan());
            }
            let scan_us = start.elapsed().as_secs_f64() * 1e6 / f64::from(iterations);
            let start = Instant::now();
            for _ in 0..iterations {
                black_box(join());
            }
            let join_us = start.elapsed().as_secs_f64() * 1e6 / f64::from(iterations);
            println!(
                "{count},{stride},{},{scan_us:.3},{join_us:.3}",
                damage.len()
            );
        }
    }
    Ok(())
}
