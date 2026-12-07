//! Headless synthetic culling benchmark; not a GPU benchmark.
use axiom_render::visibility::{Bounds, Frustum};
use glam::{Mat4, Vec3};
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let frustum = Frustum::new(Mat4::perspective_rh(1.0, 1.0, 0.1, 100.0));
    println!("instances,frames,visible,mean_cull_ms");
    for count in [1000, 10_000, 100_000] {
        let models: Vec<_> = (0..count)
            .map(|i| {
                let x = if i % 2 == 0 { 0.0 } else { 100.0 };
                Mat4::from_translation(Vec3::new(x, 0.0, -5.0))
            })
            .collect();
        let run = || {
            models
                .iter()
                .filter(|&&model| frustum.visible(model, Bounds::CUBE))
                .count()
        };
        black_box(run());
        let start = Instant::now();
        let mut visible = 0;
        for _ in 0..120 {
            visible = black_box(run());
        }
        println!(
            "{count},120,{visible},{:.6}",
            start.elapsed().as_secs_f64() * 1000.0 / 120.0
        );
    }
}
