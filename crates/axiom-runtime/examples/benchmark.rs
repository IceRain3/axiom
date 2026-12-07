//! Small, dependency-free CPU baseline. Run with --release.
use axiom_runtime::World;
use std::hint::black_box;
use std::time::Instant;

fn main() -> axiom_core::Result<()> {
    println!("entities,ticks,mean_tick_ms,entity_updates_per_second");
    for count in [1_000, 10_000, 100_000] {
        let mut world = World::default();
        for _ in 0..count {
            world.spawn("entity".into(), [0.0; 2], [1.0, 2.0])?;
        }
        world.step(120)?;
        let start = Instant::now();
        for _ in 0..10 {
            world.step(120)?;
            black_box(world.entities());
        }
        let seconds = start.elapsed().as_secs_f64();
        let ticks = 1_200.0;
        println!(
            "{count},1200,{:.6},{:.0}",
            seconds * 1_000.0 / ticks,
            f64::from(count) * ticks / seconds
        );
    }
    Ok(())
}
