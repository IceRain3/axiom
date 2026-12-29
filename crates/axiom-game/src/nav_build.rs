//! `ctx.build_nav_mesh()`: the floors agents walk on are baked again from
//! the scene as it is now, in the background. Agents walk on the old ones
//! until the new ones are ready.
use crate::behaviors::LogKind;
use crate::jobs::Job;
use crate::navigation::{NavGeometry, NavMesh, NavRuntime, NavSolid, NavTriangles, Triangles};
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell, Timer};
use crate::script_math::{fail, Outcome};
use crate::stage::Stage;
use axiom_core::Result;
use axiom_physics::shapes::{MeshShape, MESH_COMPONENT};
use axiom_physics::{Body3d, ColliderShape};
use glam::{Mat4, Vec3};
use rhai::{Dynamic, Engine, ImmutableString};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const WAITS: u8 = 0;
const DONE: u8 = 1;
const FAILED: u8 = 2;

/// A build as scripts hold it.
#[derive(Clone, Default)]
pub(crate) struct NavBuild(Arc<AtomicU8>);

impl NavBuild {
    fn is(&self, standing: u8) -> bool {
        self.0.load(Ordering::Relaxed) == standing
    }
}

/// Two corners, None for everywhere.
type Area = Option<(Vec3, Vec3)>;

/// Builds that are wanted and the one that runs.
#[derive(Default)]
pub(crate) struct NavBuilds {
    wanted: Option<(Area, Vec<NavBuild>)>,
    running: Option<(Job<NavMesh>, Vec<NavBuild>)>,
    /// How far the world was moved since the one that runs began.
    shifted: Vec3,
    /// The Console knows that agents have nothing to walk on.
    told: bool,
}

impl NavBuilds {
    pub fn shift(&mut self, by: Vec3) {
        self.shifted += by;
        if let Some((Some((middle, _)), _)) = &mut self.wanted {
            *middle += by;
        }
    }

    fn is_idle(&self) -> bool {
        self.wanted.is_none() && self.running.is_none()
    }

    /// Whether to tell now that agents have no floors, once.
    fn tells(&mut self, lacking: bool) -> bool {
        lacking && self.is_idle() && !std::mem::replace(&mut self.told, true)
    }

    fn ask(&mut self, area: Area) -> NavBuild {
        let build = NavBuild::default();
        // Those that wait together are one.
        match &mut self.wanted {
            Some((wide, builds)) => {
                *wide = wide.zip(area).map(|(a, b)| (a.0.min(b.0), a.1.max(b.1)));
                builds.push(build.clone());
            }
            None => self.wanted = Some((area, vec![build.clone()])),
        }
        build
    }
}

fn body_solid(body: &Body3d) -> NavSolid {
    let center = Vec3::from_array(body.position);
    let half = Vec3::from_array(body.half_extents);
    if body.shape == ColliderShape::Sphere {
        return NavSolid::Sphere {
            center,
            radius: half.x,
        };
    }
    // Boxes, and capsules as their boxes.
    let turn = body.orientation();
    NavSolid::Box {
        center,
        axes: [
            turn * Vec3::X * half.x,
            turn * Vec3::Y * half.y,
            turn * Vec3::Z * half.z,
        ],
    }
}

impl Stage {
    pub fn settle_nav_build(&self) {
        if let Some((job, _)) = &self.nav_build.running {
            job.settle();
        }
    }

    /// Take new floors in and start the next build.
    pub fn step_nav_builds(&mut self) {
        let done = self.nav_build.running.as_ref();
        if let Some(result) = done.and_then(|(job, _)| job.take()) {
            let builds = self.nav_build.running.take().map(|(_, builds)| builds);
            let standing = match result {
                Ok(mut mesh) => {
                    mesh.shift(self.nav_build.shifted);
                    self.navigation
                        .get_or_insert_with(|| NavRuntime::new(&Default::default(), &[]))
                        .replace_mesh(mesh);
                    DONE
                }
                Err(_) => FAILED,
            };
            for build in builds.into_iter().flatten() {
                build.0.store(standing, Ordering::Relaxed);
            }
        }
        if self.nav_build.running.is_some() {
            return;
        }
        let Some((area, builds)) = self.nav_build.wanted.take() else {
            return;
        };
        let geometry = self.nav_geometry();
        let settings = self
            .navigation
            .as_ref()
            .map(NavRuntime::bake_settings)
            .unwrap_or_default();
        let old = area.and(self.navigation.as_ref().map(|nav| nav.mesh().clone()));
        let job = Job::start(move || -> Result<NavMesh> {
            Ok(NavMesh::bake_area(old.as_ref(), &geometry, settings, area))
        });
        self.nav_build.running = Some((job, builds));
        self.nav_build.shifted = Vec3::ZERO;
    }

    /// What agents walk on and around now: colliders that stand still, and
    /// meshes and terrains without one.
    fn nav_geometry(&self) -> NavGeometry {
        let mut out = NavGeometry::default();
        let shapes = self
            .world
            .components()
            .column::<MeshShape>(MESH_COMPONENT)
            .ok();
        let walks = |node: u32| {
            let navigation = self.navigation.as_ref();
            navigation.is_some_and(|nav| nav.is_agent(node) || nav.is_obstacle(node))
        };
        for (index, object) in self.objects.iter().enumerate() {
            let owner = object.extra_of.unwrap_or(object.node);
            if !self.alive(index) || walks(object.node) || walks(owner) {
                continue;
            }
            let moves = |index: usize| {
                self.body(index)
                    .is_some_and(|body| body.inverse_mass > 0.0 || body.kinematic)
            };
            let carried = self.index.get(&owner).is_some_and(|&owner| moves(owner))
                || self.rigidbody_of(index).is_some();
            if moves(index) || carried {
                continue;
            }
            // A mesh of a script counts at once, its collider may still be
            // on its way.
            if let Some(feed) = self.mesh_colliders.get(&object.node) {
                if self.body(index).is_some_and(|body| body.trigger) {
                    continue;
                }
                if let Some(data) = feed.mesh.data() {
                    out.triangles.push(NavTriangles {
                        world: self.world_of(index),
                        triangles: Triangles::Mesh(data),
                    });
                }
                continue;
            }
            if let Some(body) = self.body(index) {
                if body.trigger {
                    continue;
                }
                if !matches!(body.shape, ColliderShape::Mesh | ColliderShape::Terrain) {
                    out.solids.push(body_solid(body));
                } else if let Some(shape) = shapes.and_then(|all| all.get(body.mesh)) {
                    out.triangles.push(NavTriangles {
                        world: Mat4::from_rotation_translation(
                            body.orientation(),
                            Vec3::from_array(body.position),
                        ),
                        triangles: Triangles::Collider(shape.0.clone()),
                    });
                }
                continue;
            }
            if let Some(solid) = self.nav_sources.get(&object.node) {
                let moved = self.world_of(index) * object.authored.matrix.inverse();
                out.solids.push(solid.moved(moved));
            }
        }
        out
    }
}

/// Functions to call when floors are ready wait as timers that are due.
pub(crate) fn finish_builds(cell: &Cell) {
    let mut host = lock(cell);
    let agents = host.stage.navigation.as_ref();
    let lacking = agents.is_some_and(NavRuntime::lacks_floors);
    if host.stage.nav_build.tells(lacking) {
        let text = "NavMesh Agents stand still: the scene has no navigation mesh. Call ctx.build_nav_mesh() once the floors are there; the agents go on by themselves when it is ready";
        host.log.push_as(LogKind::Warning, None, text);
    }
    let due = host.stage.time;
    for (build, script, function) in std::mem::take(&mut host.nav_calls) {
        if build.is(WAITS) {
            host.nav_calls.push((build, script, function));
        } else {
            host.timers.push(Timer {
                script,
                function,
                value: Dynamic::from(build.is(DONE)),
                due,
                every: None,
                step: None,
            });
        }
    }
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    fn build(
        cell: &Cell,
        ctx: &Ctx,
        area: Option<[Dynamic; 2]>,
        then: Option<ImmutableString>,
    ) -> Outcome<NavBuild> {
        let mut host = lock(cell);
        let area = match area {
            Some([center, size]) => {
                let center = host.point("build_nav_mesh", &center)?;
                let Some(size) = crate::script_math::vector(&size) else {
                    return fail("build_nav_mesh: the size of the area must be vec3(x, y, z)");
                };
                let half = size.abs() * 0.5;
                if !half.is_finite() || !center.is_finite() {
                    return fail("build_nav_mesh: the area is out of range");
                }
                Some((center - half, center + half))
            }
            None => None,
        };
        let build = host.stage.nav_build.ask(area);
        if let Some(then) = then {
            let call = (build.clone(), ctx.script, then.to_string());
            host.nav_calls.push(call);
        }
        Ok(build)
    }
    engine.register_type_with_name::<NavBuild>("nav_build");
    let shared = cell.clone();
    engine.register_fn("build_nav_mesh", move |ctx: &mut Ctx| {
        build(&shared, ctx, None, None)
    });
    let shared = cell.clone();
    engine.register_fn(
        "build_nav_mesh",
        move |ctx: &mut Ctx, then: ImmutableString| build(&shared, ctx, None, Some(then)),
    );
    let shared = cell.clone();
    engine.register_fn(
        "build_nav_mesh",
        move |ctx: &mut Ctx, center: Dynamic, size: Dynamic| {
            build(&shared, ctx, Some([center, size]), None)
        },
    );
    let shared = cell.clone();
    engine.register_fn(
        "build_nav_mesh",
        move |ctx: &mut Ctx, center: Dynamic, size: Dynamic, then: ImmutableString| {
            build(&shared, ctx, Some([center, size]), Some(then))
        },
    );
    engine.register_get("done", |build: &mut NavBuild| !build.is(WAITS));
}

#[cfg(test)]
mod tests {
    use crate::navigation::NavComponents;
    use crate::script_tests::{body, game_with, scene, script, steps, text};
    use crate::Game;

    fn play(source: &str) -> Game {
        let places = [
            (1, "Agent", None, [-6.0, 0.0, 0.0]),
            (2, "Ground", None, [0.0; 3]),
            (3, "Door", None, [0.0, 1.0, 40.0]),
        ];
        let mut components = NavComponents::default();
        components.agents.insert(1, Default::default());
        let mut door = body(3, false);
        door.half_extents = [0.5, 1.0, 9.0];
        game_with(
            &scene(&places),
            vec![door],
            &[script(1, "Agent", source)],
            |setup| setup.set_navigation(components.clone(), &[]),
        )
    }

    fn until(game: &mut Game, key: &str, wanted: &str) {
        for _ in 0..3000 {
            steps(game, 1);
            if text(game, 1, key) == wanted {
                return;
            }
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        panic!("{key} never was {wanted}: {}", text(game, 1, key));
    }

    #[test]
    fn an_agent_walks_on_a_floor_a_script_made_until_a_door_shuts() {
        let mut game = play(
            r#"fn start(ctx) {
                ctx.state.stage = "before";
                ctx.state.build = ();
                ctx.after(0.2, "make");
            }
            fn make(ctx) {
                ctx.state.path = ctx.has_path;
                let ground = ctx.find("Ground");
                ground.collider_mesh = ctx.create_mesh(#{
                    vertices: [-8.0, 0, -8, -8, 0, 8, 8, 0, 8, 8, 0, -8],
                    indices: [0, 1, 2, 0, 2, 3],
                });
                ctx.destination = vec3(6, 0, 0);
                ctx.build_nav_mesh("ready");
            }
            fn ready(ctx, done) { ctx.state.stage = if done { "ready" } else { "failed" }; }
            fn update(ctx) {
                if ctx.state.stage == "ready" && ctx.x > 5.8 {
                    ctx.state.stage = "there";
                    let door = ctx.find("Door"); door.position = vec3(0, 1, 0);
                    ctx.state.build = ctx.build_nav_mesh(vec3(0, 1, 0), vec3(3, 3, 18));
                    ctx.state.old = ctx.on_navmesh;
                }
                if ctx.state.build != () && ctx.state.build.done {
                    ctx.state.build = ();
                    ctx.state.stage = "shut";
                    ctx.destination = vec3(-6, 0, 0);
                    ctx.after(4.0, "look");
                }
            }
            fn look(ctx) { ctx.state.stage = if ctx.x > 0.5 { "kept out" } else { "through" }; }"#,
        );
        // Twice: a restart brings the floors of the start back.
        for _ in 0..2 {
            until(&mut game, "stage", "ready");
            assert_eq!(text(&game, 1, "path"), "false");
            until(&mut game, "stage", "shut");
            assert_eq!(text(&game, 1, "old"), "true");
            until(&mut game, "stage", "kept out");
            game.reset().unwrap();
            assert!(game.navigation().unwrap().mesh().is_empty());
        }
    }

    #[test]
    fn a_wrong_area_is_an_error() {
        let mut game = play("fn start(ctx) { ctx.build_nav_mesh(vec3(0, 0, 0), 5); }");
        let error = game.step(Default::default()).unwrap_err().to_string();
        assert!(error.contains("the size of the area"), "{error}");
    }
}
