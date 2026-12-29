//! Stacks whose boxes lie a little aside of each other: they stand, and soon
//! sleep.
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use glam::Vec3;

/// `stacks` of `count` boxes, each of them `aside` of the one below.
fn stacks(stacks: usize, count: usize, aside: f32, height: f32, step: f32) -> (World, Vec<u32>) {
    let mut world = World::default();
    initialize(&mut world).unwrap();
    let mut add = |body: Body3d| {
        let id = world.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        world.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    };
    add(Body3d::fixed([0.0, -0.5, 0.0], [100.0, 0.5, 100.0]));
    let mut ids = Vec::new();
    for one in 0..stacks {
        let turn = one as f32 * 0.37;
        let way = Vec3::new(turn.cos(), 0.0, turn.sin()) * aside;
        let start = Vec3::new((one % 10) as f32 * 8.0, height, (one / 10) as f32 * 8.0);
        for at in 0..count {
            let place = start + (way + Vec3::Y * step) * at as f32;
            ids.push(add(Body3d::rotating_box(place.to_array(), [0.5; 3])));
        }
    }
    (world, ids)
}

fn get(world: &World, id: u32) -> Body3d {
    let bodies = world.components().column::<Body3d>(BODY_COMPONENT);
    *bodies.unwrap().get(id).unwrap()
}

fn run(world: &mut World, seconds: usize) {
    (0..seconds).for_each(|_| world.step(60).unwrap());
}

fn awake(world: &World, ids: &[u32]) -> usize {
    let bodies = ids.iter().map(|id| get(world, *id));
    bodies.filter(|body| body.rest <= 30).count()
}

#[test]
fn stacks_aslant_stand_and_sleep() {
    for (count, aside, height, step) in [
        (5, 0.07, 3.0, 1.1),
        (5, 0.1, 1.0, 1.1),
        (4, 0.07, 3.0, 1.1),
        (3, 0.2, 1.0, 1.1),
        (6, 0.08, 2.0, 1.05),
        (8, 0.05, 1.0, 1.1),
        (10, 0.03, 0.5, 1.0),
        (12, 0.03, 2.0, 1.1),
    ] {
        let (mut world, ids) = stacks(1, count, aside, height, step);
        run(&mut world, 3);
        let what = format!("{count} by {aside} from {height}");
        assert_eq!(awake(&world, &ids), 0, "{what}");
        for (at, id) in ids.iter().enumerate() {
            let height = get(&world, *id).position[1];
            assert!((height - 0.5 - at as f32).abs() < 0.05, "{what}: {height}");
        }
    }
}

#[test]
fn many_stacks_aslant_sleep_too() {
    let (mut world, ids) = stacks(100, 5, 0.07, 3.0, 1.1);
    run(&mut world, 3);
    assert_eq!(awake(&world, &ids), 0);
    // Too far aside they fall, as they should.
    let (mut world, ids) = stacks(4, 5, 0.3, 0.5, 1.0);
    run(&mut world, 5);
    assert!(get(&world, ids[4]).position[1] < 4.0);
}

/// High ones sway longest; what is out of balance by little falls slowly at
/// first, and must not be taken for one that sways.
#[test]
fn high_stacks_sleep_and_those_out_of_balance_fall() {
    let (mut world, ids) = stacks(12, 12, 0.04, 1.0, 1.1);
    run(&mut world, 10);
    assert_eq!(awake(&world, &ids), 0);
    for (at, id) in ids.iter().enumerate() {
        let high = get(&world, *id).position[1];
        assert!((high - 0.5 - (at % 12) as f32).abs() < 0.05, "{at}: {high}");
    }
    // The middle of the weight of the upper eleven is just beyond the edge.
    for aside in [0.096, 0.1, 0.11] {
        let (mut world, ids) = stacks(1, 12, aside, 0.5, 1.0);
        run(&mut world, 12);
        let top = get(&world, ids[11]).position[1];
        assert!(top < 10.0, "{aside} stands: {top}");
    }
}

/// `cargo test --release -p axiom-physics --test leaning -- --ignored
/// --nocapture`.
#[test]
#[ignore = "a measurement"]
fn cost() {
    for (count, aside, height) in [
        (5, 0.07, 3.0),
        (5, 0.1, 1.0),
        (6, 0.08, 2.0),
        (8, 0.05, 1.0),
    ] {
        let (mut world, ids) = stacks(100, count, aside, height, 1.1);
        let mut told = String::new();
        for second in 1..=20 {
            let start = std::time::Instant::now();
            world.step(60).unwrap();
            let ms = start.elapsed().as_secs_f64() * 1000.0 / 60.0;
            if [1, 2, 3, 20].contains(&second) {
                let awake = awake(&world, &ids);
                told += &format!("  {second} s: {ms:.2} ms, {awake} awake");
            }
        }
        println!("100 x {count} by {aside}:{told}");
    }
}

/// How the stacks `STACKS=count,aside,height` go to sleep.
#[test]
#[ignore = "a measurement"]
fn going_to_sleep() {
    let what = std::env::var("STACKS").unwrap_or("30,12,0.04,1".into());
    let all: Vec<f32> = what.split(',').map(|one| one.parse().unwrap()).collect();
    let count = all[1] as usize;
    let (mut world, ids) = stacks(all[0] as usize, count, all[2], all[3], 1.1);
    for second in 1..=24 {
        let start = std::time::Instant::now();
        world.step(60).unwrap();
        let ms = start.elapsed().as_secs_f64() * 1000.0 / 60.0;
        let moving = ids.chunks(count).filter(|own| awake(&world, own) > 0);
        let (awake, stacks) = (awake(&world, &ids), moving.count());
        let speed = |id: &u32| {
            let body = get(&world, *id);
            Vec3::from_array(body.velocity).length()
        };
        let most = ids.iter().map(speed).fold(0.0, f32::max);
        println!("{second} s: {ms:.2} ms, {awake} awake in {stacks} stacks, fastest {most:.4}");
    }
}
