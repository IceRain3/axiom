//! Moving the whole world at once, for worlds so large that the numbers of
//! places far from the centre get coarse. Nothing meets, falls or is carried
//! by it, and frames show no jump.
use crate::script_math::{fail, Outcome};
use crate::stage::{Stage, MAX_COORDINATE};
use axiom_core::Result;
use axiom_physics::joint3d::{Joint3d, JOINT_COMPONENT};
use axiom_physics::{Body3d, BODY_COMPONENT};
use glam::Vec3;

pub(crate) fn add(place: &mut [f32; 3], by: Vec3) {
    *place = (Vec3::from_array(*place) + by).to_array();
}

impl Stage {
    /// Add `by` to the place of everything in the world.
    pub fn shift_world(&mut self, by: Vec3) -> Outcome<()> {
        if self.smooth.is_framing() {
            return fail("shift_world works in update, not in frame_update");
        }
        let there = |place: Vec3| (place + by).abs().max_element() <= MAX_COORDINATE;
        let roots = self.objects.iter().filter(|object| object.parent.is_none());
        let fits = |object: &crate::stage::Object| there(object.matrix.w_axis.truncate());
        if !by.is_finite() || !roots.into_iter().all(fits) {
            return fail("shift_world would put objects beyond the world limit");
        }
        crate::script_host::told(self.shift(by))
    }

    fn shift(&mut self, by: Vec3) -> Result<()> {
        self.release();
        self.forget_shown();
        // Objects that are switched off come along; those that wait in a
        // pool get their place when they are used.
        let pools = self.pools.iter();
        let pooled: std::collections::HashSet<usize> = pools
            .flat_map(|pool| pool.free.iter().flat_map(|at| pool.instances[*at].iter()))
            .copied()
            .collect();
        let waiting: Vec<u32> = (0..self.objects.len())
            .filter(|index| !pooled.contains(index))
            .map(|index| self.objects[index].entity)
            .filter(|entity| self.world.is_parked(*entity))
            .collect();
        for entity in &waiting {
            self.world.unpark(*entity)?;
        }
        let components = self.world.components_mut();
        for (_, body) in components.column_mut::<Body3d>(BODY_COMPONENT)?.iter_mut() {
            add(&mut body.position, by);
        }
        if let Ok(joints) = components.column_mut::<Joint3d>(JOINT_COMPONENT) {
            // Those that hold on to a point of the world.
            for (_, joint) in joints.iter_mut().filter(|(_, joint)| joint.b == 0) {
                add(&mut joint.anchor_b, by);
            }
        }
        let visuals =
            components.column_mut::<crate::native::RuntimeVisual>(crate::native::RUNTIME_VISUAL);
        if let Ok(visuals) = visuals {
            for (_, visual) in visuals.iter_mut() {
                add(&mut visual.transform.translation, by);
            }
        }
        for entity in waiting {
            self.world.park(entity)?;
        }
        for object in &mut self.objects {
            object.matrix.w_axis += by.extend(0.0);
            if object.parent.is_none() {
                object.local.w_axis += by.extend(0.0);
            }
        }
        if let Some(navigation) = &mut self.navigation {
            navigation.shift(by);
        }
        self.nav_build.shift(by);
        if let Some(physics) = &mut self.physics {
            physics.shift(by);
        }
        for line in &mut self.lines {
            add(&mut line.from, by);
            add(&mut line.to, by);
        }
        self.smooth.shift(by);
        self.shifted += by;
        self.shifted_total += by;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::script_tests::{body, game_with, scene, script, steps, text};
    use crate::*;

    fn at(game: &Game, node: u32) -> Vec3 {
        game.node_world(node).unwrap().w_axis.truncate()
    }

    fn world(source: &str) -> Game {
        let places = [
            (1, "Floor", None, [0.0; 3]),
            (2, "Ball", None, [0.0, 3.0, 0.0]),
            (3, "Child", Some(1), [1.0, 0.0, 0.0]),
            (4, "Off", None, [4.0, 5.0, 0.0]),
        ];
        let scripts = [script(1, "Floor", source)];
        let bodies = vec![body(1, false), body(2, true), body(4, true)];
        game_with(&scene(&places), bodies, &scripts, |_| Ok(()))
    }

    /// Everything goes on as it would have, somewhere else.
    #[test]
    fn a_shifted_world_goes_on_as_it_did() {
        let play = |shift: bool| {
            let source = format!(
                r#"fn start(ctx) {{ let off = ctx.find("Off"); off.active = false; ctx.state.off = off; }}
                fn update(ctx) {{
                    if {shift} && ctx.frame == 40 {{ ctx.shift_world(vec3(96, 0, -32)); }}
                    if ctx.frame == 60 {{ let off = ctx.state.off; off.active = true; }}
                }}"#
            );
            let mut game = world(&source);
            game.set_smooth(true);
            let mut seen = Vec::new();
            for tick in 1..=120 {
                steps(&mut game, 1);
                game.frame(0.5, 0.01).unwrap();
                let by = if shift && tick >= 40 {
                    Vec3::new(96.0, 0.0, -32.0)
                } else {
                    Vec3::ZERO
                };
                assert_eq!(game.world_shift(), by);
                seen.push([1, 2, 3].map(|node| at(&game, node) - by));
                if tick > 60 {
                    seen.last_mut().unwrap()[0] += at(&game, 4) - by;
                }
            }
            seen
        };
        for (tick, (a, b)) in play(false).into_iter().zip(play(true)).enumerate() {
            for (a, b) in a.into_iter().zip(b) {
                assert!(a.abs_diff_eq(b, 2e-3), "tick {tick}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_world_is_not_shifted_out_of_its_limits() {
        let mut game = world(
            r#"fn update(ctx) {
                ctx.state.why = "";
                try { ctx.shift_world(vec3(200000, 0, 0)); } catch (error) { ctx.state.why += error; }
            }
            fn frame_update(ctx) { try { ctx.shift_world(vec3(1, 0, 0)); } catch (error) { ctx.state.frame = "" + error; } }"#,
        );
        game.set_smooth(true);
        steps(&mut game, 1);
        game.frame(0.5, 0.01).unwrap();
        assert!(text(&game, 1, "why").contains("limit"));
        assert!(text(&game, 1, "frame").contains("not in frame_update"));
        assert_eq!(at(&game, 1), Vec3::ZERO);
        assert_eq!(game.world_shift(), Vec3::ZERO);
    }
}
