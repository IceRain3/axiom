//! A game with its own native rules, no Gate/Collect mechanics or editor.
use axiom_assets::{AssetStore, MaterialSettings};
use axiom_core::{Error, Plugin, PluginContext, Result};
use axiom_game::{
    native::{NativeLogic, NativeTick, RuntimeVisual, SpawnSpec, RUNTIME_VISUAL},
    runtime::GameRuntime,
    BodySpec, Game, Rules, FIXED_DT,
};
use axiom_input::{Action, ActionMap, Binding};
use axiom_physics::{
    contacts::{ContactConfig, ContactPhase},
    Body3d, ColliderShape, CollisionFilter,
};
use axiom_project::Project;
use axiom_scene::{Document, Node, Scene, Transform};
use serde_json::json;
use std::path::{Path, PathBuf};

const TARGET: u32 = 1;
const SCORE: &str = "arena_score";
const PROJECTILE_ASSET: &str = "demo-alt.json";

fn project(root: &Path) -> Result<Project> {
    let node = |id, name: &str, translation| Node {
        id,
        name: name.into(),
        parent: None,
        transform: Transform {
            translation,
            ..Default::default()
        },
        asset: None,
    };
    let scene = Scene::new(Document {
        version: 1,
        nodes: vec![
            node(TARGET, "Target", [3.0, 1.5, 0.0]),
            node(2, "Floor", [0.0, -0.5, 0.0]),
        ],
    })?;
    let body = |node, half_extents| BodySpec {
        node,
        half_extents,
        shape: ColliderShape::Box,
        collision: CollisionFilter::default(),
        dynamic: false,
    };
    let rules = Rules::native(vec![
        body(TARGET, [0.3, 1.5, 1.0]),
        body(2, [6.0, 0.5, 4.0]),
    ]);
    let mut project = Project::from_scene(root, &scene, Some(rules), None)?;
    let mut store = AssetStore::default();
    let id = store.load(root, Path::new(PROJECTILE_ASSET))?;
    project.visual.materials.insert(
        PROJECTILE_ASSET.into(),
        MaterialSettings::from_manifest(&store.get(id)?.material),
    );
    project.view.distance = 14.0;
    project.view.elevation = 0.5;
    Ok(project)
}

fn before(tick: &mut NativeTick<'_>) -> Result<()> {
    if tick.input().action("fire")?.pressed
        && tick
            .world()
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?
            .is_empty()
    {
        let mut body = Body3d::dynamic([-3.0, 2.0, 0.0], [0.15; 3]);
        body.velocity = [15.0, 0.0, 0.0];
        body.restitution = 0.0;
        tick.spawn(SpawnSpec {
            name: "Projectile".into(),
            visual: RuntimeVisual {
                asset: Some(PROJECTILE_ASSET.into()),
                transform: Transform {
                    scale: 0.3,
                    ..Default::default()
                },
                tint: [0.9, 0.25, 0.08, 1.0],
            },
            body: Some(body),
        })?;
    }
    Ok(())
}

fn after(tick: &mut NativeTick<'_>) -> Result<()> {
    let target = tick
        .entity_for_node(TARGET)
        .ok_or_else(|| Error("missing target".into()))?;
    let hit = {
        let visuals = tick
            .world()
            .components()
            .column::<RuntimeVisual>(RUNTIME_VISUAL)?;
        tick.contacts().and_then(|contacts| {
            contacts.events().iter().find_map(|event| {
                if event.phase == ContactPhase::End || !event.pair.contains(target) {
                    return None;
                }
                let other = if event.pair.a == target {
                    event.pair.b
                } else {
                    event.pair.a
                };
                visuals.get(other).map(|_| other)
            })
        })
    };
    if let Some(projectile) = hit {
        tick.despawn(projectile)?;
        let score = tick
            .components_mut()
            .column_mut::<i64>(SCORE)?
            .get_mut(target)
            .ok_or_else(|| Error("missing score".into()))?;
        *score += 1;
    }
    // A projectile that misses the target must not permanently block play.
    let expired = tick
        .world()
        .components()
        .column::<RuntimeVisual>(RUNTIME_VISUAL)?
        .iter()
        .find_map(|(id, _)| {
            let bodies = tick
                .world()
                .components()
                .column::<Body3d>(axiom_physics::BODY_COMPONENT)
                .ok()?;
            let body = bodies.get(id)?;
            (body.position[0] > 6.0 || body.position[1] < -1.0).then_some(id)
        });
    if let Some(id) = expired {
        tick.despawn(id)?;
    }
    Ok(())
}

struct ArenaStatus;

impl Plugin for ArenaStatus {
    fn name(&self) -> &'static str {
        "arena_status"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["game_runtime"]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.read_command(
            "score",
            "Read the native arena score",
            json!({"type":"object","additionalProperties":false}),
            json!({"type":"integer"}),
            |services, input| {
                if !input.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(Error("expected empty input".into()));
                }
                let game = services
                    .get::<Game>()
                    .ok_or_else(|| Error("missing native game".into()))?;
                Ok(json!(score(game)))
            },
        )
    }
}

fn start(root: &Path, project: &Project) -> Result<GameRuntime> {
    let map = ActionMap {
        version: 1,
        actions: vec![Action {
            name: "fire".into(),
            bindings: vec![Binding {
                control: 0,
                scale: 1.0,
            }],
        }],
    };
    project.start_game_with_plugins(
        root,
        map,
        |setup| {
            setup.allow_spawn_asset(PROJECTILE_ASSET)?;
            setup.register_component(SCORE, json!({"type":"integer"}), |value: &i64| {
                if *value < 0 {
                    return Err(Error("negative score".into()));
                }
                Ok(())
            })?;
            setup.insert_component(TARGET, SCORE, 0_i64)?;
            setup.enable_contacts(ContactConfig::default())?;
            setup.set_native_logic(NativeLogic {
                id: "native_arena",
                version: 2,
                before: Some(before),
                after: Some(after),
            })
        },
        |engine| {
            engine.add(ArenaStatus)?;
            Ok(())
        },
    )
}

fn score(game: &Game) -> i64 {
    let Some(target) = game.entity_for_node(TARGET) else {
        return 0;
    };
    game.world()
        .components()
        .column::<i64>(SCORE)
        .ok()
        .and_then(|column| column.get(target))
        .copied()
        .unwrap_or(0)
}

fn fire(runtime: &mut GameRuntime) -> Result<()> {
    runtime.set_control(0, 1.0)?;
    runtime.set_control(0, 0.0)?;
    runtime.advance(FIXED_DT)?;
    Ok(())
}

fn run_to_hit(runtime: &mut GameRuntime, expected: i64) -> Result<()> {
    for _ in 0..60 {
        runtime.advance(FIXED_DT)?;
        if score(runtime.game()) == expected {
            return Ok(());
        }
    }
    Err(Error("native arena projectile missed target".into()))
}

fn check(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(Error(message.into()));
    }
    Ok(())
}

fn verify(root: &Path, project: &Project) -> Result<()> {
    let mut game = start(root, project)?;
    let result: Result<()> = (|| {
        fire(&mut game)?;
        check(
            game.game().render_objects().any(|object| object.node == 0),
            "projectile not rendered",
        )?;
        for _ in 0..5 {
            game.advance(FIXED_DT)?;
        }
        let bytes = game.encode_session()?;
        run_to_hit(&mut game, 1)?;
        let tick = game.game().world().tick();
        check(
            game.game().render_objects().all(|object| object.node != 0),
            "hit projectile remained live",
        )?;
        game.restore_session(&bytes)?;
        run_to_hit(&mut game, 1)?;
        check(
            game.game().world().tick() == tick,
            "restored projectile replay diverged",
        )?;
        fire(&mut game)?;
        run_to_hit(&mut game, 2)?;
        check(
            game.engine().observe("arena_status.score", json!({}))? == json!(2),
            "native status plugin did not observe authoritative score",
        )?;
        game.reset()?;
        check(
            score(game.game()) == 0 && game.game().world().tick() == 0,
            "native reset failed",
        )?;
        fire(&mut game)?;
        run_to_hit(&mut game, 1)?;
        println!("Native arena acceptance: first_hit_tick={tick} score=1 replay=true reset=true");
        Ok(())
    })();
    let shutdown = game.shutdown();
    result?;
    shutdown
}

struct Launch {
    assets: PathBuf,
    project: Option<PathBuf>,
    write_project: Option<PathBuf>,
    desktop: bool,
}

impl Launch {
    fn parse(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Self> {
        let mut result = Self {
            assets: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets")),
            project: None,
            write_project: None,
            desktop: false,
        };
        let mut root_set = false;
        let mut args = args.into_iter();
        while let Some(flag) = args.next() {
            match flag.to_str() {
                Some("--assets") if !root_set => {
                    result.assets = args.next().ok_or_else(|| Error("missing asset root".into()))?.into();
                    root_set = true;
                }
                Some("--project") if result.project.is_none() => {
                    result.project = Some(args.next().ok_or_else(|| Error("missing project path".into()))?.into());
                }
                Some("--write-project") if result.write_project.is_none() => {
                    result.write_project = Some(args.next().ok_or_else(|| Error("missing output project path".into()))?.into());
                }
                Some("--desktop") if !result.desktop => result.desktop = true,
                _ => return Err(Error("usage: native_arena [--assets root] [--project file | --write-project file] [--desktop]".into())),
            }
        }
        if result.write_project.is_some() && (result.project.is_some() || result.desktop) {
            return Err(Error(
                "write-project cannot be combined with project or desktop".into(),
            ));
        }
        Ok(result)
    }
}

fn main() -> Result<()> {
    let launch = Launch::parse(std::env::args_os().skip(1))?;
    let root = launch.assets.as_path();
    let project = match &launch.project {
        Some(path) => Project::load(path)?,
        None => project(root)?,
    };
    if let Some(path) = launch.write_project {
        return project.save_new(&path, &project.validate_assets(root)?);
    }
    #[cfg(not(feature = "desktop"))]
    if launch.desktop {
        return Err(Error("build with the desktop feature for a window".into()));
    }
    #[cfg(feature = "desktop")]
    if launch.desktop {
        use axiom_game::desktop::DesktopControls;
        use axiom_game::desktop::{DesktopGame, Presentation};
        let runtime = start(root, &project)?;
        let mut settings = project.desktop_settings();
        settings.controls = DesktopControls {
            keyboard: vec![],
            mouse: vec![(axiom_game::desktop::MouseButton::Left, 0)],
        };
        return DesktopGame::new(root, runtime, settings)?
            .with_presentation(Presentation {
                camera: None,
                title: Some(|game| {
                    format!(
                        "AXIOM Native Arena | Score: {} | Click: fire | R: reset | Esc: quit",
                        score(game)
                    )
                }),
            })
            .run();
    }
    verify(root, &project)
}

#[test]
fn independent_native_game_acceptance() {
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"));
    let project = project(root).unwrap();
    // Round-trip the actual project format; the host selects the native code.
    let bytes = serde_json::to_vec(&project).unwrap();
    let project = Project::from_json(&bytes).unwrap();
    verify(root, &project).unwrap();
}

#[test]
fn explicit_package_arguments_are_validated() {
    let parse = |args: &[&str]| Launch::parse(args.iter().map(std::ffi::OsString::from));
    let launch = parse(&["--assets", "asset folder", "--project", "arena.json"]).unwrap();
    assert_eq!(launch.assets, PathBuf::from("asset folder"));
    assert_eq!(launch.project, Some(PathBuf::from("arena.json")));
    assert!(parse(&["--assets"]).is_err());
    assert!(parse(&["--desktop", "--write-project", "arena.json"]).is_err());
    assert!(parse(&["--unknown"]).is_err());
}
