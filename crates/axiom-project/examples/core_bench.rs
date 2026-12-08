//! Bounded release workload distributions. No model, GUI or physical devices.
use axiom_assets::AssetStore;
use axiom_core::{Error, Result};
use axiom_game::{
    native::{NativeLogic, NativeTick, RuntimeVisual, SpawnSpec, RUNTIME_VISUAL},
    runtime::GameRuntime,
    Rules, FIXED_DT,
};
use axiom_input::ActionMap;
use axiom_physics::{
    contacts::{ContactConfig, ContactTracker},
    initialize, Body3d, BODY_COMPONENT,
};
use axiom_runtime::{ComponentKind, Entity, World};
use axiom_scene::{Document, Scene, Transform};
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;

const WARMUP: usize = 10;
const SAMPLES: usize = 80;

fn measure(
    label: &str,
    count: usize,
    payload: usize,
    mut run: impl FnMut() -> Result<()>,
) -> Result<()> {
    for _ in 0..WARMUP {
        run()?;
    }
    let mut samples = [0.0; SAMPLES];
    for sample in &mut samples {
        let start = Instant::now();
        run()?;
        *sample = start.elapsed().as_secs_f64() * 1e6;
    }
    samples.sort_unstable_by(f64::total_cmp);
    let at = |percent: usize| samples[(SAMPLES - 1) * percent / 100];
    println!(
        "{label},{count},{payload},{SAMPLES},{:.3},{:.3},{:.3},{:.3}",
        at(50),
        at(95),
        at(99),
        samples[SAMPLES - 1]
    );
    Ok(())
}

fn queries() -> Result<()> {
    for count in [1_000, 10_000, 100_000] {
        let mut world = World::default();
        world.register_kind("health", ComponentKind::I64)?;
        world.register_kind("damage", ComponentKind::I64)?;
        for index in 0..count {
            let id = world.spawn("entity".into(), [0.0; 2], [0.0; 2])?;
            world.insert_component(id, "health", 100_i64)?;
            if index % 10 == 0 {
                world.insert_component(id, "damage", 1_i64)?;
            }
        }
        let health = world.components().column::<i64>("health")?;
        let damage = world.components().column::<i64>("damage")?;
        let payload = count * std::mem::size_of::<Entity>()
            + (health.len() + damage.len())
                * (std::mem::size_of::<u32>() + std::mem::size_of::<i64>());
        measure("ecs_join_10pct", count, payload, || {
            let mut sum = 0;
            health.for_each_join(damage, |_, a, b| sum += a - b);
            if black_box(sum) != 99 * damage.len() as i64 {
                return Err(Error("join result mismatch".into()));
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn physics() -> Result<()> {
    for count in [100, 256, 1_000] {
        let mut world = World::default();
        initialize(&mut world)?;
        let floor = world.spawn("floor".into(), [0.0; 2], [0.0; 2])?;
        world.insert_component(
            floor,
            BODY_COMPONENT,
            Body3d::fixed([0.0, -0.5, 0.0], [100.0, 0.5, 100.0]),
        )?;
        for index in 0..count {
            let id = world.spawn("body".into(), [0.0; 2], [0.0; 2])?;
            let position = [(index % 32) as f32 * 2.0, 0.5, (index / 32) as f32 * 2.0];
            world.insert_component(id, BODY_COMPONENT, Body3d::dynamic_sphere(position, 0.5))?;
        }
        let mut tracker = ContactTracker::new(ContactConfig::default())?;
        let payload = (count + 1)
            * (std::mem::size_of::<Entity>()
                + std::mem::size_of::<Body3d>()
                + std::mem::size_of::<u32>());
        measure("physics_resting_spheres_contacts", count, payload, || {
            world.step(1)?;
            tracker.sample(&world)?;
            if black_box(tracker.pairs().len()) != count {
                return Err(Error("resting contact count mismatch".into()));
            }
            Ok(())
        })?;
    }
    Ok(())
}

fn spawn<const N: usize>(tick: &mut NativeTick<'_>) -> Result<()> {
    if tick.world().tick() == 0 {
        for index in 0..N {
            tick.spawn(SpawnSpec {
                name: "visual".into(),
                visual: RuntimeVisual {
                    asset: None,
                    transform: Transform {
                        translation: [(index % 64) as f32, 0.0, (index / 64) as f32],
                        ..Default::default()
                    },
                    tint: [1.0; 4],
                },
                body: None,
            })?;
        }
    }
    for visual in tick
        .components_mut()
        .column_mut::<RuntimeVisual>(RUNTIME_VISUAL)?
        .values_mut()
    {
        visual.transform.rotation[1] += 0.001;
    }
    Ok(())
}

fn objects<const N: usize>() -> Result<()> {
    let scene = Scene::new(Document::default())?;
    let mut host = GameRuntime::with_setup(
        &scene,
        &Rules::native(vec![]),
        ActionMap::default(),
        |setup| {
            setup.set_native_logic(NativeLogic {
                id: "benchmark",
                version: 1,
                before: Some(spawn::<N>),
                after: None,
            })
        },
    )?;
    host.advance(FIXED_DT)?;
    let payload = N
        * (std::mem::size_of::<Entity>()
            + std::mem::size_of::<RuntimeVisual>()
            + std::mem::size_of::<u32>());
    let result = measure("native_visual_fixed_extract", N, payload, || {
        host.advance(FIXED_DT)?;
        let mut count = 0;
        for object in host.game().render_objects() {
            black_box(object.matrix);
            count += 1;
        }
        if count != N {
            return Err(Error("native visual count mismatch".into()));
        }
        Ok(())
    });
    let shutdown = host.shutdown();
    result?;
    shutdown
}

fn resources() -> Result<()> {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
    let path = Path::new("demo.json");
    let mut store = AssetStore::default();
    let id = store.load(root, path)?;
    let payload = store.resident_payload_bytes();
    store.unload(id)?;
    measure("asset_decode_unload", 1, payload, || {
        let id = store.load(root, path)?;
        if store.resident_payload_bytes() != payload {
            return Err(Error("asset payload changed".into()));
        }
        black_box(store.get(id)?);
        store.unload(id)?;
        if !store.is_empty() || store.resident_payload_bytes() != 0 {
            return Err(Error("asset cache did not release ownership".into()));
        }
        Ok(())
    })
}

fn main() -> Result<()> {
    println!("workload,count,logical_payload_bytes,samples,p50_us,p95_us,p99_us,max_us");
    queries()?;
    physics()?;
    objects::<100>()?;
    objects::<1000>()?;
    objects::<4096>()?;
    resources()?;
    #[cfg(target_os = "linux")]
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status
            .lines()
            .filter(|line| line.starts_with("VmHWM:") || line.starts_with("VmRSS:"))
        {
            println!("# {line}");
        }
    }
    Ok(())
}
