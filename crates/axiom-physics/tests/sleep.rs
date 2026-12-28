//! Heaps that lie still are left alone until something happens to them.
use axiom_physics::contacts::{ContactConfig, ContactTracker};
use axiom_physics::{initialize, Body3d, BODY_COMPONENT};
use axiom_runtime::World;
use glam::{Quat, Vec3};

struct Game(World);

impl Game {
    fn new() -> Self {
        let mut world = World::default();
        initialize(&mut world).unwrap();
        Self(world)
    }

    fn add(&mut self, body: Body3d) -> u32 {
        let id = self.0.spawn("body".into(), [0.0; 2], [0.0; 2]).unwrap();
        self.0.insert_component(id, BODY_COMPONENT, body).unwrap();
        id
    }

    fn floor(&mut self) -> u32 {
        self.add(Body3d::fixed([0.0, -0.5, 0.0], [30.0, 0.5, 30.0]))
    }

    fn run(&mut self, ticks: u32) {
        for _ in 0..ticks {
            self.0.step(1).unwrap();
        }
    }

    fn get(&self, id: u32) -> Body3d {
        let bodies = self.0.components().column::<Body3d>(BODY_COMPONENT);
        *bodies.unwrap().get(id).unwrap()
    }

    fn at(&self, id: u32) -> Vec3 {
        Vec3::from_array(self.get(id).position)
    }

    fn edit(&mut self, id: u32, edit: impl Fn(&mut Body3d)) {
        let bodies = self.0.components_mut().column_mut::<Body3d>(BODY_COMPONENT);
        edit(bodies.unwrap().get_mut(id).unwrap());
    }

    fn asleep(&self, id: u32) -> bool {
        self.get(id).rest > 30
    }

    fn tower(&mut self, x: f32, count: usize) -> Vec<u32> {
        (0..count)
            .map(|at| self.add(Body3d::rotating_box([x, 0.5 + at as f32, 0.0], [0.5; 3])))
            .collect()
    }
}

#[test]
fn a_tower_of_twenty_and_a_pyramid_stand_and_sleep() {
    let mut game = Game::new();
    game.floor();
    let mut ids = game.tower(-15.0, 20);
    // 12 at the bottom: 78 in all.
    for row in 0..12 {
        for place in 0..12 - row {
            let x = (place as f32 - (12 - row) as f32 / 2.0) * 1.02;
            ids.push(game.add(Body3d::rotating_box([x, 0.5 + row as f32, 0.0], [0.5; 3])));
        }
    }
    let before: Vec<Vec3> = ids.iter().map(|id| game.at(*id)).collect();
    game.run(20 * 60);
    for (id, before) in ids.iter().zip(before) {
        let moved = game.at(*id) - before;
        assert!(moved.length() < 0.03, "{before} moved by {moved}");
        assert!(game.asleep(*id));
    }
}

#[test]
fn what_is_taken_from_a_sleeping_tower_wakes_it() {
    for change in 0..5 {
        let mut game = Game::new();
        let floor = game.floor();
        let ids = game.tower(0.0, 5);
        let other = game.tower(10.0, 3);
        game.run(180);
        assert!(ids.iter().chain(&other).all(|id| game.asleep(*id)));
        match change {
            // The lowest one is gone, or was put elsewhere.
            0 => game.0.despawn(ids[0]).unwrap(),
            1 => game.edit(ids[0], |body| body.position[2] = 8.0),
            // It is hit, and falls out from under the others.
            2 => game.edit(ids[0], |body| {
                body.apply_impulse_at(Vec3::Z * 40.0, Vec3::from_array(body.position));
            }),
            // It is a ghost now.
            3 => game.edit(ids[0], |body| body.trigger = true),
            // The floor goes down.
            _ => game.edit(floor, |body| body.position[1] = -1.5),
        }
        game.run(90);
        let top = game.at(ids[4]).y;
        assert!(top < 4.5 - 0.3, "{change}: {top}");
        // The other tower was none of that, but for the floor.
        let slept = game.asleep(other[0]) && (game.at(other[2]).y - 2.5).abs() < 0.01;
        assert_eq!(slept, change != 4, "{change}");
    }
}

#[test]
fn speeds_hits_and_moved_things_wake_a_heap() {
    let slept = |game: &mut Game| {
        game.floor();
        let ids = game.tower(0.0, 3);
        game.run(180);
        assert!(ids.iter().all(|id| game.asleep(*id)));
        ids
    };
    // A speed given to the top one.
    let mut game = Game::new();
    let ids = slept(&mut game);
    game.edit(ids[2], |body| body.velocity = [0.0, 5.0, 0.0]);
    game.run(20);
    assert!(game.at(ids[2]).y > 3.0);
    // A ball thrown at it.
    let mut game = Game::new();
    let ids = slept(&mut game);
    let mut ball = Body3d::rolling_sphere([-4.0, 2.5, 0.0], 0.4);
    ball.velocity = [15.0, 0.0, 0.0];
    ball.inverse_mass = 0.2;
    game.add(ball);
    game.run(60);
    assert!(game.at(ids[2]).x > 0.5, "{}", game.at(ids[2]));
    // A wall that is moved into it, and one that appears in it.
    let mut game = Game::new();
    let ids = slept(&mut game);
    let wall = game.add(Body3d::fixed([-3.0, 2.0, 0.0], [0.5, 2.0, 2.0]));
    for _ in 0..60 {
        game.edit(wall, |body| body.position[0] += 0.05);
        game.run(1);
    }
    assert!(game.at(ids[1]).x > 0.8, "{}", game.at(ids[1]));
    let mut game = Game::new();
    let ids = slept(&mut game);
    game.add(Body3d::fixed([-0.8, 2.5, 0.0], [0.5, 0.4, 2.0]));
    game.run(30);
    assert!(game.at(ids[2]).x > 0.15, "{}", game.at(ids[2]));
}

/// Something that lies on a lift goes with it, however slow it is.
#[test]
fn nothing_sleeps_on_a_slow_lift() {
    let mut game = Game::new();
    let lift = game.add(Body3d {
        kinematic: true,
        ..Body3d::fixed([0.0, 0.0, 0.0], [2.0, 0.5, 2.0])
    });
    let low = game.add(Body3d::rotating_box([0.0, 1.0, 0.0], [0.5; 3]));
    let high = game.add(Body3d::rotating_box([0.0, 2.0, 0.0], [0.5; 3]));
    let speed = -0.03;
    let mut height = 0.0;
    for _ in 0..600 {
        height += speed / 60.0;
        game.edit(lift, |body| {
            body.position[1] = height;
            body.velocity = [0.0, speed, 0.0];
        });
        game.run(1);
    }
    assert!((game.at(low).y - height - 1.0).abs() < 0.01);
    assert!((game.at(high).y - height - 2.0).abs() < 0.01);
}

/// The contacts of sleepers are still told, and so is their end.
#[test]
fn contacts_of_sleepers_are_told() {
    let mut game = Game::new();
    let floor = game.floor();
    let ids = game.tower(0.0, 2);
    let mut tracker = ContactTracker::new(ContactConfig::default()).unwrap();
    let mut pairs = |game: &mut Game, ticks: usize| {
        for _ in 0..ticks {
            game.run(1);
            tracker.sample(&game.0).unwrap();
        }
        let pairs = tracker.pairs().iter();
        pairs.map(|pair| (pair.a, pair.b)).collect::<Vec<_>>()
    };
    let all = [(floor, ids[0]), (ids[0], ids[1])];
    assert_eq!(pairs(&mut game, 180), all);
    assert!(game.asleep(ids[0]));
    assert_eq!(pairs(&mut game, 5), all);
    // A zone put over them hears of them.
    let mut zone = Body3d::fixed([0.0, 1.0, 0.0], [1.0, 0.2, 1.0]);
    zone.trigger = true;
    let zone = game.add(zone);
    let seen = pairs(&mut game, 1);
    assert!(seen.contains(&(ids[0], zone)) && seen.contains(&(ids[1], zone)));
    game.edit(ids[1], |body| body.velocity = [0.0, 6.0, 0.0]);
    assert_eq!(pairs(&mut game, 20), [(floor, ids[0]), (ids[0], zone)]);
}

/// Going back to a checkpoint in the middle of a heap repeats it bit by bit.
#[test]
fn a_heap_repeats_after_a_rollback() {
    let mut game = Game::new();
    game.floor();
    let ids: Vec<u32> = (0..60)
        .map(|at| {
            let place = [
                (at % 3) as f32 * 1.2,
                1.0 + (at / 6) as f32 * 1.1,
                (at / 3 % 2) as f32 * 1.1,
            ];
            let mut body = Body3d::rotating_box(place, [0.5, 0.4, 0.3]);
            body.angular.as_mut().unwrap().orientation =
                Quat::from_rotation_y(at as f32).to_array();
            game.add(body)
        })
        .collect();
    // In the middle of falling, and with a part of it asleep.
    for ticks in [40, 400] {
        game.run(ticks);
        let checkpoint = game.0.checkpoint().unwrap();
        let all = |game: &Game| ids.iter().map(|id| game.get(*id)).collect::<Vec<_>>();
        game.run(120);
        let once = all(&game);
        game.0.rollback(checkpoint).unwrap();
        game.run(120);
        assert!(all(&game) == once, "{ticks}: not the same again");
    }
}
