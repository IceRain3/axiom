//! What is seen between two ticks. The simulation goes on in steps of a
//! sixtieth; a frame shows every object on its way from where it was before
//! the last step to where it is after it. Only pictures and the scripts that
//! run once a frame (`frame_update`) see that: nothing of the simulation is
//! moved by it, and a host that does not ask for it sees the ticks.
use crate::stage::{check_matrix, Matrices, Stage};
use axiom_core::Result;
use glam::{Mat3, Mat4, Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};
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

/// A matrix that can be mixed: scale, turn, place.
type Parts = (Vec3, Quat, Vec3);

/// How an object goes from one tick to the next.
#[derive(Clone, Copy)]
enum Way {
    /// It is there at once, in the world or as it is to its parent.
    There,
    /// With its parent, to which it is as before.
    Carried(Mat4),
    /// On its own in the world.
    World(Parts, Parts),
    /// On its own relative to its parent, which may be on its way too.
    Beside(Parts, Parts),
}

#[derive(Default)]
pub(crate) struct Smooth {
    pub on: bool,
    /// How far between the ticks the last frame is, 0…1.
    pub share: f32,
    /// World matrices after the tick before the last one, and after that.
    before: Matrices,
    now: Matrices,
    who: Vec<Who>,
    /// Room for the next `who`.
    old: Vec<Who>,
    /// What each object was to its parent after the last tick.
    own: Vec<Mat4>,
    /// How far each object went in the last tick, in the world and to its
    /// parent.
    stride: Vec<[f32; 2]>,
    /// The same in the tick before.
    last: Vec<[f32; 2]>,
    /// Those that are there at once whatever their way, and those that got
    /// another parent.
    odd: BTreeMap<usize, (bool, bool)>,
    /// Those that are somewhere else than before, parents first, and how
    /// each of them goes.
    moving: Vec<(usize, Option<usize>, Way)>,
    /// The place of an object among them, counted from one.
    slot: Vec<u32>,
    touched: BTreeMap<usize, Touched>,
    /// Where all objects are seen; those that do not move are where they
    /// are in `now`.
    seen: Matrices,
    /// A frame is being worked out.
    framing: bool,
    /// What scripts put somewhere else in this frame, with all below.
    aside: BTreeSet<usize>,
    shown: bool,
    /// Nodes that scripts do not want smoothed.
    pub rough: BTreeSet<u32>,
    /// Objects that were teleported since the last tick.
    pub teleported: BTreeSet<usize>,
}

fn parts(matrix: Mat4) -> Option<Parts> {
    let parts = matrix.to_scale_rotation_translation();
    let again = Mat4::from_scale_rotation_translation(parts.0, parts.1, parts.2);
    // One that is sheared has no parts.
    let size = parts.0.abs().max_element().max(1e-6);
    again
        .abs_diff_eq(matrix, 1e-3 * size.max(1.0))
        .then_some(parts)
}

/// `share` of the way from one to the other.
fn mix(from: &Parts, to: &Parts, share: f32) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        from.0.lerp(to.0, share),
        from.1.slerp(to.1, share),
        from.2.lerp(to.2, share),
    )
}

/// Where the way begins and ends. What a script set in a frame is there.
fn ends(from: Mat4, to: Mat4, touched: Touched) -> Option<(Parts, Parts)> {
    let (mut from, to) = (parts(from)?, parts(to)?);
    if touched.turned {
        (from.0, from.1) = (to.0, to.1);
    }
    if touched.placed {
        from.2 = to.2;
    }
    Some((from, to))
}

/// Whether going this far in a tick is being somewhere else at once.
fn jumps(went: f32, last: f32) -> bool {
    went > JUMP && went > last * 3.0
}

impl Smooth {
    pub fn is_framing(&self) -> bool {
        self.framing
    }

    /// The whole world was moved: everything is on the same way as before,
    /// somewhere else.
    pub fn shift(&mut self, by: Vec3) {
        for matrices in [&mut self.before, &mut self.now, &mut self.seen] {
            for matrix in Arc::make_mut(matrices) {
                matrix.w_axis += by.extend(0.0);
            }
        }
    }
}

impl Stage {
    /// The parent an object follows: nothing else places it.
    fn followed(&self, index: usize) -> Option<usize> {
        self.objects[index]
            .parent
            .filter(|_| self.driven_matrix(index, self.body(index)).is_none())
    }

    /// A tick is over: frames after it go from the one before to it.
    pub fn remember(&mut self) {
        if !self.smooth.on {
            return;
        }
        let now = self.matrices();
        let count = now.len();
        let awake = self.awake();
        // What it says of those that wait in a pool is old, and does not
        // count: they come back in another incarnation.
        let mut who = std::mem::take(&mut self.smooth.old);
        who.resize(count, (u32::MAX, None, false));
        for &index in awake.iter() {
            let times = self.incarnations.get(index).copied().unwrap_or_default();
            who[index] = (times, self.objects[index].parent, self.alive(index));
        }
        let others = self.stock.take_changed();
        let smooth = &mut self.smooth;
        smooth.shown = false;
        smooth.touched.clear();
        smooth.odd.clear();
        std::mem::swap(&mut smooth.last, &mut smooth.stride);
        smooth.before = std::mem::replace(&mut smooth.now, now.clone());
        let teleported = std::mem::take(&mut smooth.teleported);
        let old = std::mem::replace(&mut smooth.who, who);
        // New objects were nowhere before.
        let known = smooth.before.len();
        if known != count {
            let before = Arc::make_mut(&mut smooth.before);
            before.truncate(count);
            before.extend(&now[known.min(count)..]);
            smooth.last.resize(count, [0.0; 2]);
            smooth.own.resize(count, Mat4::ZERO);
            smooth.slot.resize(count, 0);
            smooth.seen = now.clone();
        } else if others {
            smooth.seen = now.clone();
        } else {
            // The others are there already.
            let seen = Arc::make_mut(&mut smooth.seen);
            for (index, ..) in &smooth.moving {
                seen[*index] = now[*index];
            }
        }
        for (index, ..) in std::mem::take(&mut smooth.moving) {
            if let Some(slot) = self.smooth.slot.get_mut(index) {
                *slot = 0;
            }
        }
        self.smooth.stride.clear();
        self.smooth.stride.resize(count, [0.0; 2]);
        let before = &self.smooth.before;
        let moved = |at: &usize| before[*at] != now[*at];
        let wanted: Vec<usize> = awake.iter().copied().filter(moved).collect();
        let mut order = Vec::with_capacity(wanted.len());
        for index in wanted {
            self.queue(index, &mut order);
        }
        // Looked up once: every object asks for its body.
        let follows: Vec<Option<usize>> = {
            let components = self.world.components();
            let bodies = components
                .column::<axiom_physics::Body3d>(axiom_physics::BODY_COMPONENT)
                .ok();
            let follows = |index: &usize| {
                let object = &self.objects[*index];
                let body = bodies.and_then(|bodies| bodies.get(object.entity));
                object
                    .parent
                    .filter(|_| self.driven_matrix(*index, body).is_none())
            };
            order.iter().map(follows).collect()
        };
        self.smooth.moving.reserve(order.len());
        for (index, parent) in order.into_iter().zip(follows) {
            let same = old.get(index).is_some_and(|old| {
                let new = &self.smooth.who[index];
                (old.0, old.2) == (new.0, new.2)
            });
            let moved = old.get(index).map(|old| old.1) != Some(self.smooth.who[index].1);
            let at_once = !same
                || teleported.contains(&index)
                || self.smooth.rough.contains(&self.objects[index].node);
            if at_once || moved {
                self.smooth.odd.insert(index, (at_once, moved));
            }
            self.plan(index, parent);
        }
        self.smooth.old = old;
        let mut own = std::mem::take(&mut self.smooth.own);
        own.resize(count, Mat4::ZERO);
        for &index in awake.iter() {
            own[index] = self.local_of(index);
        }
        self.smooth.own = own;
    }

    /// Put an object that moves behind those above it that do.
    fn queue(&mut self, index: usize, order: &mut Vec<usize>) {
        let from = order.len();
        let mut current = Some(index);
        while let Some(at) = current {
            let still = self.smooth.before[at] == self.smooth.now[at];
            if self.smooth.slot[at] != 0 || (still && !self.smooth.touched.contains_key(&at)) {
                break;
            }
            // Its place is told below.
            self.smooth.slot[at] = u32::MAX;
            order.push(at);
            current = self.objects[at].parent;
        }
        order[from..].reverse();
    }

    /// Find out how an object goes from the last tick but one to the last.
    fn plan(&mut self, index: usize, parent: Option<usize>) {
        let smooth = &self.smooth;
        let (at_once, other_parent) = smooth.odd.get(&index).copied().unwrap_or_default();
        let (a, b) = (smooth.before[index], smooth.now[index]);
        let touched = smooth.touched.get(&index).copied().unwrap_or_default();
        let last = smooth.last[index];
        let went = a.w_axis.distance(b.w_axis);
        // Constraints put it elsewhere than its parent and its place say.
        let plain = self.constraints.is_none();
        let free = |at_once: bool| match ends(a, b, touched) {
            Some((from, to)) if !at_once => Way::World(from, to),
            _ => Way::There,
        };
        let (way, aside) = match parent {
            None => (free(at_once || jumps(went, last[0])), 0.0),
            Some(parent) => {
                let carried = plain
                    && !other_parent
                    && !smooth.touched.contains_key(&index)
                    && smooth.own[index] == self.local_of(index);
                if carried {
                    (Way::Carried(smooth.own[index]), 0.0)
                } else {
                    let from = smooth.before[parent].inverse() * a;
                    let to = smooth.now[parent].inverse() * b;
                    let aside = smooth.now[parent]
                        .transform_vector3((to.w_axis - from.w_axis).truncate())
                        .length();
                    // Its parent is somewhere else at once and it is not: it
                    // was put back to where it was in the world.
                    let slot = smooth.slot[parent];
                    let above = smooth.moving.get((slot as usize).wrapping_sub(1));
                    let leapt = above.is_some_and(|(_, _, way)| matches!(way, Way::There));
                    let back = went < aside && (leapt || jumps(aside, last[1]));
                    let own = other_parent || back;
                    let way = if at_once {
                        Way::There
                    } else if own {
                        free(jumps(went, last[0]))
                    } else {
                        match ends(from, to, touched) {
                            Some((from, to)) if !jumps(aside, last[1]) => Way::Beside(from, to),
                            _ => Way::There,
                        }
                    };
                    (way, aside)
                }
            }
        };
        let smooth = &mut self.smooth;
        smooth.stride[index] = [went, aside];
        match smooth.slot[index] {
            0 | u32::MAX => {
                smooth.moving.push((index, parent, way));
                smooth.slot[index] = smooth.moving.len() as u32;
            }
            slot => smooth.moving[slot as usize - 1] = (index, parent, way),
        }
    }

    /// A frame begins, `share` of a tick after the last one: until
    /// [`Stage::end_frame`] objects are where they are seen.
    pub fn begin_frame(&mut self, share: f32) {
        let smooth = &mut self.smooth;
        smooth.share = share.clamp(0.0, 1.0);
        smooth.shown = false;
        if !smooth.on || smooth.now.len() != self.objects.len() {
            return;
        }
        smooth.framing = true;
        if smooth.moving.is_empty() {
            return;
        }
        let share = smooth.share;
        let seen = Arc::make_mut(&mut smooth.seen);
        for (index, parent, way) in &smooth.moving {
            seen[*index] = match (way, parent) {
                (Way::World(from, to), _) => mix(from, to, share),
                (Way::Carried(own), Some(parent)) => seen[*parent] * *own,
                (Way::Beside(from, to), Some(parent)) => seen[*parent] * mix(from, to, share),
                (Way::There, Some(parent)) => {
                    seen[*parent] * (smooth.now[*parent].inverse() * smooth.now[*index])
                }
                _ => smooth.now[*index],
            };
        }
    }

    /// The matrix of an object during a frame; `None` outside of one.
    pub(crate) fn seen_world(&self, index: usize) -> Option<Mat4> {
        let smooth = &self.smooth;
        if !smooth.framing {
            return None;
        }
        let mut below = Mat4::IDENTITY;
        let mut current = index;
        // Up to one that is on its way, or that is where it is by itself.
        for _ in 0..=self.objects.len() {
            let moves = smooth.slot.get(current).is_some_and(|slot| *slot != 0);
            if moves && !smooth.aside.contains(&current) {
                return Some(smooth.seen[current] * below);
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
        let framing = std::mem::take(&mut self.smooth.framing);
        let done = work(self);
        self.smooth.framing = framing;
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
        smooth.aside.extend(below);
        if let Some(place) = Arc::make_mut(&mut smooth.seen).get_mut(index) {
            *place = world;
            // This one is known again; those below follow it.
            smooth.aside.remove(&index);
            if smooth.slot[index] == 0 {
                smooth.moving.push((index, None, Way::There));
                smooth.slot[index] = smooth.moving.len() as u32;
            }
        }
        Ok(())
    }

    /// The frame is over: remember what it shows. Whether a script moved
    /// something for the simulation too.
    pub fn end_frame(&mut self) -> bool {
        if !self.smooth.framing {
            return false;
        }
        // Joined or gone during the frame: the next tick knows them.
        let known = self.smooth.now.len();
        let whole = known == self.objects.len();
        let changed: BTreeSet<usize> = self
            .smooth
            .touched
            .keys()
            .flat_map(|index| self.subtree(*index))
            .filter(|index| *index < known)
            .collect();
        if changed.is_empty() {
            self.smooth.framing = false;
            self.smooth.shown = whole;
            return false;
        }
        let seen: Vec<(usize, Option<Mat4>)> = changed
            .iter()
            .map(|index| (*index, self.seen_world(*index)))
            .collect();
        self.smooth.framing = false;
        self.smooth.aside.clear();
        let now: Vec<Mat4> = changed.iter().map(|index| self.world_of(*index)).collect();
        let smooth = &mut self.smooth;
        let shown = Arc::make_mut(&mut smooth.seen);
        for (index, world) in seen {
            shown[index] = world.unwrap_or(shown[index]);
        }
        let places = Arc::make_mut(&mut smooth.now);
        for (index, world) in changed.iter().zip(now) {
            places[*index] = world;
        }
        // Those that did not move before come behind their parents.
        let mut order: Vec<usize> = changed.into_iter().collect();
        order.sort_by_key(|index| self.depth(*index));
        let late = order
            .iter()
            .any(|index| matches!(self.smooth.slot[*index], 0) || self.parent_later(*index));
        for &index in &order {
            let was = self.smooth.stride[index];
            self.plan(index, self.followed(index));
            self.smooth.stride[index] = was;
        }
        if late {
            self.sort_moving();
        }
        self.smooth.shown = whole;
        true
    }

    fn depth(&self, index: usize) -> usize {
        let mut depth = 0;
        let mut current = self.objects[index].parent;
        while let Some(parent) = current {
            depth += 1;
            if depth > self.objects.len() {
                break;
            }
            current = self.objects[parent].parent;
        }
        depth
    }

    /// Whether the parent of a moving object comes after it.
    fn parent_later(&self, index: usize) -> bool {
        let slot = |index: usize| self.smooth.slot[index];
        self.objects[index]
            .parent
            .is_some_and(|parent| slot(parent) > slot(index))
    }

    fn sort_moving(&mut self) {
        let mut moving = std::mem::take(&mut self.smooth.moving);
        moving.sort_by_cached_key(|(index, ..)| self.depth(*index));
        for (at, (index, ..)) in moving.iter().enumerate() {
            self.smooth.slot[*index] = at as u32 + 1;
        }
        self.smooth.moving = moving;
    }

    /// World matrices as the last frame shows them, for whoever draws.
    pub fn shown(&self) -> Matrices {
        if self.smooth.shown {
            self.smooth.seen.clone()
        } else {
            self.matrices()
        }
    }

    pub fn is_shown(&self) -> bool {
        self.smooth.shown
    }

    pub fn set_shown(&mut self, shown: bool) {
        self.smooth.shown = shown;
    }

    /// Something was moved from outside: it is seen where it is.
    pub fn forget_shown(&mut self) {
        self.smooth.shown = false;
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

    /// The origin of a large world is put back by hand: the parent jumps and
    /// its child is put back to where it was.
    #[test]
    fn a_child_that_stays_while_its_parent_jumps_is_seen_to_stay() {
        for jump in [96.0, 1.0] {
            let mut game = smooth(&format!(
                r#"fn start(ctx) {{ ctx.state.back = 0.0; ctx.state.own = 3.0; }}
                fn update(ctx) {{
                    let child = ctx.child("Child");
                    ctx.x -= 0.07;
                    if ctx.frame % 10 == 0 {{
                        ctx.state.back += {jump:?};
                        if {jump:?} > 2.0 {{ ctx.x += {jump:?}; }} else {{ ctx.teleport(ctx.position + vec3({jump:?}, 0, 0)); }}
                    }}
                    child.local_position = vec3(3.0 - ctx.state.back, 0, 0);
                }}"#
            ));
            for tick in 1..=45 {
                steps(&mut game, 1);
                let end = 3.0 - 0.07 * tick as f32;
                for share in [0.0, 0.3, 0.7, 1.0] {
                    game.frame(share, DT).unwrap();
                    let seen = x(&game, 2);
                    assert!(
                        tick == 1 || (end - 1e-3..end + 0.071).contains(&seen),
                        "tick {tick}, {share}: {seen}, not {end}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_object_that_changes_its_parent_goes_on_its_way() {
        let mut game = smooth(
            r#"fn update(ctx) {
                let child = ctx.find("Child");
                child.x += 0.5;
                if ctx.frame == 5 { child.parent = ctx.find("Camera"); }
                if ctx.frame == 8 { child.parent = (); }
            }"#,
        );
        for tick in 1..=12 {
            steps(&mut game, 1);
            game.frame(0.5, DT).unwrap();
            assert!(
                (x(&game, 2) - (0.5 * tick as f32 - 0.25)).abs() < 1e-4,
                "{tick}"
            );
        }
    }

    /// The plan of a tick shows what working everything out anew in every
    /// frame would.
    #[test]
    fn the_plan_shows_the_same_as_mixing_every_matrix() {
        let places = [
            (1, "Root", None, [0.0; 3]),
            (2, "Arm", Some(1), [2.0, 0.0, 0.0]),
            (3, "Hand", Some(2), [1.0, 1.0, 0.0]),
            (4, "Still", None, [5.0, 0.0, 0.0]),
            (5, "On still", Some(4), [0.0, 1.0, 0.0]),
            (6, "Finger", Some(3), [0.5, 0.0, 0.0]),
        ];
        let source = r#"fn update(ctx) {
            if ctx.frame % 7 < 5 { ctx.x += 0.3; ctx.yaw += 20.0; }
            let hand = ctx.find("Hand");
            if ctx.frame % 3 != 0 { hand.local_rotation = vec3(0, 0, ctx.frame * 9); }
            let other = ctx.find("On still");
            if ctx.frame % 4 == 1 { other.y += 0.2; }
        }"#;
        let scripts = [script(1, "Root", source)];
        let mut game = game_with(&scene(&places), vec![], &scripts, |_| Ok(()));
        game.set_smooth(true);
        let parent = [None, Some(0), Some(1), None, Some(3), Some(2)];
        let ticked = |game: &Game| game.stage.matrices().to_vec();
        let mut before = ticked(&game);
        for tick in 0..60 {
            steps(&mut game, 1);
            let now = ticked(&game);
            for share in [0.2, 0.9] {
                game.frame(share, DT).unwrap();
                let mut expected: Vec<Mat4> = Vec::new();
                for (at, parent) in parent.iter().enumerate() {
                    let of = |all: &[Mat4]| match parent {
                        Some(parent) => all[*parent].inverse() * all[at],
                        None => all[at],
                    };
                    let [a, b] = [of(&before), of(&now)].map(|m| m.to_scale_rotation_translation());
                    let own = Mat4::from_scale_rotation_translation(
                        a.0.lerp(b.0, share),
                        a.1.slerp(b.1, share),
                        a.2.lerp(b.2, share),
                    );
                    expected.push(parent.map_or(own, |parent| expected[parent] * own));
                }
                for (at, expected) in expected.iter().enumerate() {
                    let seen = game.node_world(at as u32 + 1).unwrap();
                    assert!(seen.abs_diff_eq(*expected, 1e-4), "tick {tick}, {at}");
                }
            }
            before = now;
        }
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
                std::hint::black_box(game.render_objects().count());
            }
            let frame = start.elapsed() / 100;
            let start = std::time::Instant::now();
            steps(&mut game, 100);
            let tick = start.elapsed() / 100;
            eprintln!("4000 objects, {what}: {frame:?} a frame, {tick:?} a tick");
        }
    }
}
