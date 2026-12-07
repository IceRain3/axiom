//! Headless fixed-step collision workload, including world.step overhead.
use axiom_core::Result;
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use std::hint::black_box;
use std::time::Instant;

fn main() -> Result<()> {
    println!("dynamic_bodies,static_bodies,ticks,mean_tick_ms");
    for count in [100, 1000, 2500] {
        let mut world = World::default();
        initialize(&mut world)?;
        let floor = world.spawn("floor".into(), [0.0; 2], [0.0; 2])?;
        world.insert_component(
            floor,
            BODY_COMPONENT,
            Body3d::fixed([0.0, -0.5, 0.0], [80.0, 0.5, 80.0]),
        )?;
        let side = (count as f32).sqrt().ceil() as usize;
        for i in 0..count {
            let id = world.spawn("box".into(), [0.0; 2], [0.0; 2])?;
            let position = [
                (i % side) as f32 * 1.5 - 40.0,
                2.0,
                (i / side) as f32 * 1.5 - 40.0,
            ];
            world.insert_component(id, BODY_COMPONENT, Body3d::dynamic(position, [0.5; 3]))?;
        }
        world.step(120)?;
        let start = Instant::now();
        world.step(120)?;
        black_box(world.components().column::<Body3d>(BODY_COMPONENT)?);
        println!(
            "{count},1,120,{:.6}",
            start.elapsed().as_secs_f64() * 1000.0 / 120.0
        );
    }
    Ok(())
}
