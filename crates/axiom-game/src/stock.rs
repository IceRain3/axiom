//! Prefab instances that wait to be used. There may be many more of them than
//! objects in the game, so nothing that runs each tick looks at them.
use crate::stage::Stage;
use glam::Mat4;
use std::sync::{Arc, OnceLock};

#[derive(Default)]
pub(crate) struct Stock {
    waiting: Vec<bool>,
    /// Where each object rests, for those that wait.
    places: Vec<Mat4>,
    /// The objects that do not wait, once somebody asked.
    awake: OnceLock<Arc<Vec<usize>>>,
    /// Some began or ceased to wait since [`Stock::take_changed`].
    changed: bool,
    /// Another number whenever some did.
    pub version: u64,
}

impl Stock {
    pub fn waits(&self, index: usize) -> bool {
        self.waiting.get(index).copied().unwrap_or(false)
    }

    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    fn set(&mut self, index: usize, waits: bool, place: Mat4) {
        self.waiting[index] = waits;
        self.places[index] = place;
        self.awake = OnceLock::new();
        self.changed = true;
        self.version += 1;
    }
}

impl Stage {
    /// The objects that do not wait in a pool, in order.
    pub fn awake(&self) -> Arc<Vec<usize>> {
        let all = 0..self.objects.len();
        let list = || Arc::new(all.filter(|&at| !self.stock.waits(at)).collect());
        self.stock.awake.get_or_init(list).clone()
    }

    /// Room for the matrices of all objects, those that wait in place.
    pub fn resting_places(&self) -> Vec<Mat4> {
        if self.stock.places.len() == self.objects.len() {
            self.stock.places.clone()
        } else {
            self.objects.iter().map(|object| object.matrix).collect()
        }
    }

    /// An instance is used from now on, or waits again.
    pub fn stock(&mut self, objects: &[usize], waits: bool) {
        for &index in objects {
            self.stock.set(index, waits, self.objects[index].matrix);
        }
    }

    /// Objects joined at the end, these of them wait. What was there before
    /// is not gone through: a game may have very many objects.
    pub fn add_stock(&mut self, waiting: &[usize]) {
        let known = self.stock.waiting.len();
        let new = self.objects[known..].iter().map(|object| object.matrix);
        self.stock.places.extend(new);
        self.stock.waiting.resize(self.objects.len(), false);
        for &index in waiting {
            self.stock.waiting[index] = true;
        }
        self.stock.awake = OnceLock::new();
        self.stock.changed = true;
        self.stock.version += 1;
    }

    /// Find out anew who waits: the objects or the pools are others.
    pub fn take_stock(&mut self) {
        self.stock = Stock {
            waiting: vec![false; self.objects.len()],
            places: self.objects.iter().map(|object| object.matrix).collect(),
            awake: OnceLock::new(),
            changed: true,
            version: self.stock.version + 1,
        };
        for pool in &self.pools {
            for instance in &pool.free {
                for &index in &pool.instances[*instance] {
                    self.stock.waiting[index] = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{game_with, scene, script, steps, text};
    use crate::*;

    /// Instances that wait are left out of the ticks, and are whole when
    /// they are used: once, again, and after a restart.
    #[test]
    fn waiting_instances_are_passed_over_until_they_are_used() {
        let places = [
            (1, "Main", None, [0.0; 3]),
            (10, "Bot", None, [1.0, 0.0, 0.0]),
            (11, "Hand", Some(10), [0.0, 2.0, 0.0]),
            (20, "Bot", None, [1.0, 0.0, 0.0]),
            (21, "Hand", Some(20), [0.0, 2.0, 0.0]),
        ];
        let source = r#"fn update(ctx) {
            if ctx.frame % 4 == 1 {
                ctx.state.bot = ctx.instantiate("Bot.aprefab", vec3(ctx.frame, 0, 0));
                ctx.state.hand = ctx.state.bot.child("Hand").position.y;
            }
            if ctx.frame % 4 == 3 { ctx.state.bot.destroy(); }
        }"#;
        let pools = vec![Pool {
            path: "Bot.aprefab".into(),
            roots: vec![10, 20],
        }];
        let scripts = [script(1, "Main", source)];
        let mut game = game_with(&scene(&places), vec![], &scripts, |setup| {
            setup.set_pools(pools.clone())
        });
        game.set_smooth(true);
        for _ in 0..2 {
            assert_eq!(*game.stage.awake(), [0]);
            for round in 0..5 {
                steps(&mut game, 1);
                assert_eq!(game.stage.awake().len(), 3, "round {round}");
                assert_eq!(text(&game, 1, "hand"), "2.0");
                let bot = game.stage.awake()[1];
                game.frame(0.5, 0.0).unwrap();
                // There at once, not on its way from where it waited.
                let seen = game.node_world(game.stage.objects[bot + 1].node).unwrap();
                let wanted = Vec3::new(round as f32 * 4.0 + 1.0, 2.0, 0.0);
                assert_eq!(seen.w_axis.truncate(), wanted);
                steps(&mut game, 3);
                assert_eq!(*game.stage.awake(), [0]);
            }
            game.reset().unwrap();
        }
    }
}
