//! What is seen between two ticks. The simulation goes on in steps of a
//! sixtieth; a frame shows every object on its way from where it was before
//! the last step to where it is after it. Only pictures and the scripts that
//! run once a frame (`frame_update`) see that: nothing of the simulation is
//! moved by it, and a host that does not ask for it sees the ticks.
use crate::stage::{check_matrix, Matrices, Stage};
use axiom_core::Result;
use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Nothing goes this far in a tick unless it is somewhere else at once, or
/// it has gone at such a speed before.
const JUMP: f32 = 2.0;

/// What a script did to an object since the last tick, in a frame.
#[derive(Clone, Copy, Default)]
struct Touched {
    placed: bool,
    turned: bool,
}

/// Who an object was at a tick: another one is not on its way from it.
type Who = (u32, Option<usize>, bool);

#[derive(Default)]
pub(crate) struct Smooth {
    pub on: bool,
    /// How far between the ticks the last frame is, 0…1.
    pub share: f32,
    /// World matrices after the tick before the last one, and after that.
    before: Vec<Mat4>,
    now: Vec<Mat4>,
    who: Vec<Who>,
    /// How far each object went in the last tick.
    stride: Vec<f32>,
    /// Those that are somewhere else than before.
    moving: Vec<usize>,
    /// Those that are there at once.
    jumped: BTreeSet<usize>,
    touched: BTreeMap<usize, Touched>,
    /// During a frame: where the moving objects are seen.
    between: Option<HashMap<usize, Mat4>>,
    shown: Option<Matrices>,
    /// Nodes that scripts do not want smoothed.
    pub rough: BTreeSet<u32>,
    /// Objects that were teleported since the last tick.
    pub teleported: BTreeSet<usize>,
}

fn parts(matrix: Mat4) -> Option<(Vec3, Quat, Vec3)> {
    let parts = matrix.to_scale_rotation_translation();
    let again = Mat4::from_scale_rotation_translation(parts.0, parts.1, parts.2);
    // One that is sheared has no parts.
    let size = parts.0.abs().max_element().max(1e-6);
    again
        .abs_diff_eq(matrix, 1e-3 * size.max(1.0))
        .then_some(parts)
}

/// `share` of the way from `a` to `b`.
fn mix(a: Mat4, b: Mat4, share: f32, touched: Touched) -> Mat4 {
    let (Some(from), Some(to)) = (parts(a), parts(b)) else {
        return b;
    };
    let (scale, turn) = if touched.turned {
        (to.0, to.1)
    } else {
        (from.0.lerp(to.0, share), from.1.slerp(to.1, share))
    };
    let place = if touched.placed {
        to.2
    } else {
        from.2.lerp(to.2, share)
    };
    Mat4::from_scale_rotation_translation(scale, turn, place)
}

impl Stage {
    /// A tick is over: frames after it go from the one before to it.
    pub fn remember(&mut self) {
        if !self.smooth.on {
            return;
        }
        let now = self.matrices();
        let who: Vec<Who> = (0..self.objects.len())
            .map(|index| {
                let times = self.incarnations.get(index).copied().unwrap_or_default();
                (times, self.objects[index].parent, self.alive(index))
            })
            .collect();
        let smooth = &mut self.smooth;
        smooth.shown = None;
        smooth.touched.clear();
        smooth.jumped.clear();
        smooth.moving.clear();
        smooth.before = std::mem::take(&mut smooth.now);
        smooth.now.clone_from(&now);
        let teleported = std::mem::take(&mut smooth.teleported);
        let old = std::mem::replace(&mut smooth.who, who);
        smooth.stride.resize(now.len(), 0.0);
        // New objects were nowhere before.
        let known = smooth.before.len();
        smooth.before.extend(&now[known.min(now.len())..]);
        for index in 0..now.len() {
            let (a, b) = (smooth.before[index], now[index]);
            let same = old.get(index) == Some(&smooth.who[index]);
            let went = a.w_axis.distance(b.w_axis);
            let last = std::mem::replace(&mut smooth.stride[index], went);
            if a == b {
                continue;
            }
            smooth.moving.push(index);
            let jump = went > JUMP && went > last * 3.0;
            let rough = smooth.rough.contains(&self.objects[index].node);
            if !same || jump || rough || teleported.contains(&index) {
                smooth.jumped.insert(index);
            }
        }
    }

    /// A frame begins, `share` of a tick after the last one: until
    /// [`Stage::end_frame`] objects are where they are seen.
    pub fn begin_frame(&mut self, share: f32) {
        self.smooth.share = share.clamp(0.0, 1.0);
        if !self.smooth.on || self.smooth.now.len() != self.objects.len() {
            self.smooth.shown = None;
            return;
        }
        let share = share.clamp(0.0, 1.0);
        let mut seen: HashMap<usize, Mat4> = HashMap::with_capacity(self.smooth.moving.len());
        let moving = std::mem::take(&mut self.smooth.moving);
        for &index in &moving {
            self.see(index, share, &mut seen);
        }
        self.smooth.moving = moving;
        self.smooth.between = Some(seen);
    }

    fn see(&self, index: usize, share: f32, seen: &mut HashMap<usize, Mat4>) -> Mat4 {
        if let Some(known) = seen.get(&index) {
            return *known;
        }
        let smooth = &self.smooth;
        let (a, b) = (smooth.before[index], smooth.now[index]);
        let touched = smooth.touched.get(&index).copied().unwrap_or_default();
        if a == b && !smooth.touched.contains_key(&index) {
            // It and all above it stand still.
            return b;
        }
        let jumped = smooth.jumped.contains(&index);
        let parent = self.objects[index]
            .parent
            .filter(|_| self.driven_matrix(index, self.body(index)).is_none());
        let world = match parent {
            // On its way relative to a parent that is on its own.
            Some(parent) => {
                let above = self.see(parent, share, seen);
                let own = smooth.now[parent].inverse() * b;
                let own = if jumped {
                    own
                } else {
                    mix(smooth.before[parent].inverse() * a, own, share, touched)
                };
                above * own
            }
            None if jumped => b,
            None => mix(a, b, share, touched),
        };
        seen.insert(index, world);
        world
    }

    /// The matrix of an object during a frame; `None` outside of one.
    pub(crate) fn seen_world(&self, index: usize) -> Option<Mat4> {
        let between = self.smooth.between.as_ref()?;
        let mut below = Mat4::IDENTITY;
        let mut current = index;
        // Up to one that is on its way, or that is where it is by itself.
        for _ in 0..=self.objects.len() {
            if let Some(world) = between.get(&current) {
                return Some(*world * below);
            }
            if let Some(world) = self.driven_matrix(current, self.body(current)) {
                return Some(world * below);
            }
            below = self.local_of(current) * below;
            match self.objects[current].parent {
                Some(parent) => current = parent,
                None => return Some(below),
            }
        }
        Some(below)
    }

    /// Do something with where the objects are for the simulation.
    pub fn in_tick<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let between = self.smooth.between.take();
        let done = work(self);
        self.smooth.between = between;
        done
    }

    /// A script puts an object somewhere during a frame. What it left as it
    /// was seen stays on its way: one that is only turned goes on moving.
    pub(crate) fn place_seen(&mut self, index: usize, world: Mat4) -> Result<()> {
        check_matrix(world)?;
        let seen = self.seen_world(index).unwrap_or(world);
        let far =
            |a: glam::Vec4, b: glam::Vec4| !a.abs_diff_eq(b, 1e-5 * (1.0 + b.abs().max_element()));
        let placed = far(world.w_axis, seen.w_axis);
        let turned = !Mat3::from_mat4(world).abs_diff_eq(Mat3::from_mat4(seen), 1e-5);
        self.in_tick(|stage| {
            let now = stage.world_of(index);
            let mut target = if turned { world } else { now };
            target.w_axis = if placed { world.w_axis } else { now.w_axis };
            stage.set_world(index, target)
        })?;
        let below = self.subtree(index);
        let smooth = &mut self.smooth;
        let touched = smooth.touched.entry(index).or_default();
        touched.placed |= placed;
        touched.turned |= turned;
        if let Some(between) = &mut smooth.between {
            for child in &below {
                between.remove(child);
            }
            between.insert(index, world);
        }
        Ok(())
    }

    /// The frame is over: remember what it shows. Whether a script moved
    /// something for the simulation too.
    pub fn end_frame(&mut self) -> bool {
        if self.smooth.between.is_none() {
            return false;
        }
        let changed: BTreeSet<usize> = self
            .smooth
            .touched
            .keys()
            .flat_map(|index| self.subtree(*index))
            .collect();
        let mut shown = self.smooth.now.clone();
        // Joined or gone during the frame: the next tick knows them.
        let known = shown.len();
        for (index, world) in self.smooth.between.iter().flatten() {
            if *index < known {
                shown[*index] = *world;
            }
        }
        for &index in changed.iter().filter(|index| **index < known) {
            if let Some(world) = self.seen_world(index) {
                shown[index] = world;
            }
        }
        self.smooth.between = None;
        for &index in changed.iter().filter(|index| **index < known) {
            let world = self.world_of(index);
            self.smooth.now[index] = world;
            if !self.smooth.moving.contains(&index) {
                self.smooth.moving.push(index);
            }
        }
        self.smooth.shown = (known == self.objects.len()).then(|| Arc::new(shown));
        !changed.is_empty()
    }

    /// World matrices as the last frame shows them, for whoever draws.
    pub fn shown(&self) -> Matrices {
        match &self.smooth.shown {
            Some(shown) => shown.clone(),
            None => self.matrices(),
        }
    }

    pub fn smooth_shown(&self) -> Option<Matrices> {
        self.smooth.shown.clone()
    }

    pub fn set_smooth_shown(&mut self, shown: Option<Matrices>) {
        self.smooth.shown = shown;
    }

    /// Something was moved from outside: it is seen where it is.
    pub fn forget_shown(&mut self) {
        self.smooth.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{body, game_with, scene, script, steps, text};
    use crate::*;

    fn x(game: &Game, node: u32) -> f32 {
        game.node_world(node).unwrap().w_axis.x
    }

    fn smooth(source: &str) -> Game {
        let places = [
            (1, "Mover", None, [0.0; 3]),
            (2, "Child", Some(1), [0.0, 0.0, 2.0]),
            (3, "Camera", None, [0.0; 3]),
        ];
        let mut game = game_with(
            &scene(&places),
            vec![],
            &[script(1, "Mover", source)],
            |_| Ok(()),
        );
        game.set_smooth(true);
        game
    }

    const DT: f32 = 1.0 / 240.0;

    #[test]
    fn frames_show_objects_on_their_way() {
        let mut game = smooth("fn update(ctx) { ctx.x += 1.0; ctx.yaw += 30.0; }");
        steps(&mut game, 3);
        let mut seen = Vec::new();
        for share in [0.0, 0.25, 0.5, 0.75, 1.0] {
            game.frame(share, DT).unwrap();
            seen.push(x(&game, 1));
            // The child stays at its distance while its parent turns.
            let [mover, child] = [1, 2].map(|node| game.node_world(node).unwrap().w_axis);
            assert!((mover.distance(child) - 2.0).abs() < 1e-3);
            let drawn = game.render_objects().find(|object| object.node == 1);
            assert!(drawn.is_none_or(|object| object.matrix.w_axis.x == x(&game, 1)));
        }
        assert_eq!(seen, [2.0, 2.25, 2.5, 2.75, 3.0]);
        // The simulation knows nothing of it.
        steps(&mut game, 1);
        game.frame(1.0, DT).unwrap();
        assert_eq!(x(&game, 1), 4.0);
        // A host that does not ask sees the ticks.
        game.set_smooth(false);
        steps(&mut game, 1);
        game.frame(0.0, DT).unwrap();
        assert_eq!(x(&game, 1), 5.0);
    }

    #[test]
    fn what_jumps_is_there_at_once() {
        for source in [
            "fn update(ctx) { if ctx.frame == 3 { ctx.x = 50.0; } }",
            "fn update(ctx) { if ctx.frame == 3 { ctx.teleport(vec3(0.5, 0, 0)); } }",
            "fn start(ctx) { ctx.smooth = false; } fn update(ctx) { ctx.x += 0.5; }",
        ] {
            let mut game = smooth(source);
            steps(&mut game, 3);
            let there = x(&game, 1);
            assert!(there >= 0.5);
            game.frame(0.5, DT).unwrap();
            assert_eq!(x(&game, 1), there, "{source}");
            assert_eq!(x(&game, 2), there, "its children too: {source}");
        }
        // One that is fast all the time is not a jump.
        let mut game = smooth("fn update(ctx) { ctx.x += 5.0; }");
        steps(&mut game, 5);
        game.frame(0.5, DT).unwrap();
        assert_eq!(x(&game, 1), 22.5);
    }

    #[test]
    fn scripts_run_in_every_frame_and_lose_no_mouse() {
        let mut game = smooth(
            r#"fn start(ctx) { ctx.state.seen = 0.0; ctx.state.ticked = 0.0; ctx.state.calls = 0; ctx.state.time = 0.0; ctx.state.downs = 0; }
            fn update(ctx) { ctx.state.ticked += ctx.mouse_dx; ctx.x += 1.0; }
            fn frame_update(ctx) {
                ctx.state.calls += 1; ctx.state.time += ctx.dt; ctx.state.seen += ctx.mouse_dx;
                if ctx.key_down("E") { ctx.state.downs += 1; }
                ctx.yaw = ctx.state.seen;
                let eye = ctx.find("Camera");
                eye.position = ctx.position + vec3(0, 2, 0);
            }"#,
        );
        steps(&mut game, 2);
        let mut moved = 0.0;
        for frame in 0..40 {
            moved += 3.0;
            game.set_pointer(events::PointerInput {
                motion: [3.0, 0.0],
                inside: true,
                ..Default::default()
            });
            if frame == 5 {
                game.set_key("E", true);
            }
            if frame % 4 == 3 {
                steps(&mut game, 1);
            }
            let share = (frame % 4) as f32 / 4.0 + 0.25;
            game.frame(share % 1.0, DT).unwrap();
            // The camera goes with what is seen, not a tick behind.
            assert!((x(&game, 3) - x(&game, 1)).abs() < 1e-4, "frame {frame}");
        }
        assert_eq!(text(&game, 1, "calls"), "40");
        assert_eq!(text(&game, 1, "downs"), "1");
        assert_eq!(text(&game, 1, "seen"), format!("{moved:.1}"));
        assert_eq!(text(&game, 1, "ticked"), format!("{moved:.1}"));
        let time: f32 = text(&game, 1, "time").parse().unwrap();
        assert!((time - 40.0 * DT).abs() < 1e-4);
        // Turning in frames did not hold the mover back: a metre a tick.
        steps(&mut game, 1);
        game.frame(1.0, DT).unwrap();
        assert!((x(&game, 1) - 13.0).abs() < 1e-3, "{}", x(&game, 1));
    }

    /// A body that is turned in frames falls as it would by itself.
    #[test]
    fn frames_leave_the_simulation_alone() {
        let run = |source: &str, frames: bool| {
            let places = [(1, "Body", None, [0.0, 50.0, 0.0])];
            let mut game = game_with(
                &scene(&places),
                vec![body(1, true)],
                &[script(1, "Body", source)],
                |_| Ok(()),
            );
            game.set_smooth(frames);
            for _ in 0..60 {
                steps(&mut game, 1);
                if frames {
                    for share in [0.1, 0.4, 0.9] {
                        game.frame(share, DT).unwrap();
                    }
                }
            }
            game.set_smooth(false);
            game.node_world(1).unwrap().w_axis.y
        };
        let alone = run("fn update(ctx) {}", false);
        assert!(alone < 46.0, "it falls: {alone}");
        assert_eq!(run("fn update(ctx) {}", true), alone);
        let turned = run("fn frame_update(ctx) { ctx.yaw += 1.0; }", true);
        assert!((turned - alone).abs() < 1e-3, "{turned} {alone}");
    }

    #[test]
    fn a_mistake_in_a_frame_is_told_like_others() {
        let mut game = smooth("fn frame_update(ctx) { ctx.nonsense(); }");
        steps(&mut game, 1);
        let error = game.frame(0.5, DT).unwrap_err();
        assert!(error.0.contains("nonsense"), "{error}");
        game.set_script_errors_stop(false);
        game.frame(0.5, DT).unwrap();
        game.frame(0.5, DT).unwrap();
        assert_eq!(game.drain_script_logs().len(), 1, "switched off");
    }

    /// `cargo test --release -p axiom-game --lib frame_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "measures"]
    fn frame_costs() {
        for (what, moves) in [("still", false), ("all moving", true)] {
            let places: Vec<_> = (1..=4000)
                .map(|node| {
                    (
                        node,
                        "Thing",
                        (node > 1).then_some(1),
                        [node as f32, 0.0, 0.0],
                    )
                })
                .collect();
            let source = if moves {
                "fn update(ctx) { ctx.x += 0.1; }"
            } else {
                ""
            };
            let scripts = [script(1, "Thing", source)];
            let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
            game.set_smooth(true);
            steps(&mut game, 3);
            let start = std::time::Instant::now();
            for _ in 0..100 {
                game.frame(0.5, DT).unwrap();
            }
            eprintln!("4000 objects, {what}: {:?} a frame", start.elapsed() / 100);
        }
    }
}
