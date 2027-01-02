//! Generic shipping player. No editor or authoring dependencies.
use axiom_core::{Error, Result};
use axiom_game::desktop::{DesktopGame, DesktopWindow, LoadedGame, Opening, Presentation};
use axiom_game::runtime::GameRuntime;
use axiom_project::{CompiledInput, Project, ProjectSettings};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Everything a scene of the package is played with.
#[derive(Clone)]
struct Package {
    directory: PathBuf,
    root: PathBuf,
    settings: ProjectSettings,
    input: CompiledInput,
    /// Only seeing whether it starts.
    checks: bool,
}

/// A started scene, and its pictures until the game has them.
type Playable = (Project, GameRuntime, Vec<Arc<axiom_assets::Picture>>);

impl Package {
    /// The scene with the prefabs its scripts create, started.
    fn start(&self, project: &Project) -> Result<Playable> {
        let mut pictures = project.read_pictures(&self.root);
        let playable = project.for_play(&self.root)?;
        // Those of prefabs come later.
        pictures.extend(playable.project.read_pictures(&self.root));
        for warning in &playable.warnings {
            eprintln!("AXIOM: {warning}");
        }
        let mut runtime = playable
            .project
            .start_project_game(&self.root, &self.input)?;
        self.settings.apply(&mut runtime, self.checks);
        Ok((playable.project, runtime, pictures))
    }

    /// A started scene with its pictures and meshes, on any thread.
    fn load(&self, (project, mut runtime, _pictures): Playable) -> Result<(Project, LoadedGame)> {
        let desktop = match project.project_desktop_settings(&self.settings, &self.input) {
            Ok(desktop) => desktop,
            Err(error) => {
                runtime.shutdown()?;
                return Err(error);
            }
        };
        let game = DesktopGame::load(&self.root, runtime, desktop)?;
        Ok((project, game))
    }

    /// A loaded scene for the window of the one before, with its sound device
    /// and its gamepads.
    fn followed((project, game): (Project, LoadedGame)) -> DesktopGame {
        let game = DesktopGame::from_loaded(game);
        #[cfg(feature = "desktop-audio")]
        let game = project.with_sounds(game);
        #[cfg(not(feature = "desktop-audio"))]
        let _ = project;
        game
    }

    /// A loaded scene with what belongs to the window: sound, gamepads.
    fn shown(&self, (project, game): (Project, LoadedGame)) -> Result<DesktopGame> {
        let game = DesktopGame::from_loaded(game);
        #[cfg(not(feature = "desktop-audio"))]
        let _ = project;
        #[cfg(feature = "desktop-gamepad")]
        let game = {
            let (game, error) = game.with_gamepads(&self.input.slots);
            // Nobody misses what no action uses.
            if let Some(error) = error.filter(|_| self.input.uses_gamepads()) {
                eprintln!("AXIOM: playing without gamepads: {error}");
            }
            game
        };
        #[cfg(feature = "desktop-audio")]
        let game = {
            let (game, error) = project.with_scene_audio(&self.root, game);
            if let Some(error) = error {
                eprintln!("AXIOM: playing without sound: {error}");
            }
            game
        };
        Ok(game)
    }
}

fn first_scene(directory: &Path) -> Result<Project> {
    let path = directory.join("project.ascene");
    Project::load(&if path.exists() {
        path
    } else {
        directory.join("project.axiom.json")
    })
}

/// The first scene, read and started on a thread of its own.
type Started = std::thread::JoinHandle<Result<Playable>>;

/// The whole game of a package, ready to be played.
fn play(package: &Package, scene: Started, saves: Option<PathBuf>) -> Result<DesktopGame> {
    let scene = scene
        .join()
        .map_err(|_| Error("the scene could not be read".into()))?;
    let mut game = package.shown(package.load(scene?)?)?;
    if let Some(saves) = saves {
        game = game.with_saves(saves);
    }
    let others = package.clone();
    Ok(game
        .with_scene_loader(Arc::new(move |name| {
            let loaded = Project::load_named_scene(&others.root, name)?;
            let loaded = others.load(others.start(&loaded)?)?;
            Ok(Box::new(move || Ok(Package::followed(loaded))))
        }))
        .with_presentation(Presentation {
            camera: None,
            title: Some(|game| {
                if game.native_mode() {
                    return format!(
                        "AXIOM Game | {} | R: reset | Space: pause | Esc: quit",
                        game.behavior_status().unwrap_or_else(|| "Playing".into())
                    );
                }
                let status = if game.won() { "Victory" } else { "Playing" };
                format!(
                    "AXIOM Game | {status} | {}/{} | WASD | R: reset | Space: pause | Esc: quit",
                    game.score(),
                    game.target()
                )
            }),
        }))
}

fn main() {
    if let Err(error) = run() {
        eprintln!("AXIOM: the game ends: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let exe = std::env::current_exe().map_err(|error| Error(error.to_string()))?;
    let directory = exe
        .parent()
        .ok_or_else(|| Error("missing executable directory".into()))?;
    let root = directory.join("assets");
    // Input actions, title and window from ProjectSettings.json (defaults
    // when the package has none).
    let settings = ProjectSettings::load(&root)?;
    let input = settings.compile_input()?;
    let saves = axiom_project::saves_file(&settings.product_name);
    let checks = std::env::args_os().len() > 1;
    if let Some(folder) = axiom_project::cache_folder() {
        axiom_game::modules::keep_compiled_in(folder);
    }
    // Those the build compiled, and what had to be compiled since.
    let shaders = directory.join("shaders");
    let kept = axiom_project::cache_folder().map(|folder| folder.join("shaders"));
    axiom_render::gpu::keep_shaders(vec![shaders.clone()], kept);
    let package = Package {
        directory: directory.to_owned(),
        root,
        settings,
        input,
        checks,
    };
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => {
            // The window is there while the scene is read and compiled.
            let window = DesktopWindow {
                title: Some(package.settings.product_name.clone()),
                size: [
                    package.settings.window.width,
                    package.settings.window.height,
                ],
                fullscreen: package.settings.window.fullscreen,
            };
            let kept = saves.clone();
            // It is read while the system opens the window and the graphics
            // card.
            let reader = package.clone();
            let scene: Started = std::thread::spawn(move || {
                let project = first_scene(&reader.directory)?;
                reader.start(&project)
            });
            axiom_game::desktop::open(Opening {
                window,
                saves,
                load: Box::new(move || play(&package, scene, kept)),
            })
        }
        [flag] if flag == "--verify" => {
            // Every scene the game can reach starts and runs a tick.
            let project = first_scene(directory)?;
            let scenes = project.linked_scenes(&package.root)?;
            for project in std::iter::once(&project).chain(scenes.values()) {
                let (playable, mut runtime, _) = package.start(project)?;
                playable.validate_images()?;
                runtime.advance(axiom_game::FIXED_DT)?;
                runtime.shutdown()?;
            }
            println!(
                "AXIOM package verified: {} scene nodes, {} assets, {} more scenes",
                project.scene.nodes.len(),
                project.visual.materials.len(),
                scenes.len()
            );
            Ok(())
        }
        // At the end of a build: compile what the game draws with, so that
        // no player waits for it.
        [flag] if flag == "--prepare-shaders" => {
            let project = first_scene(directory)?;
            let scenes = project.linked_scenes(&package.root)?;
            let mut all = std::collections::BTreeMap::new();
            for project in std::iter::once(&project).chain(scenes.values()) {
                for shader in project
                    .for_play(&package.root)?
                    .project
                    .shaders(&package.root)
                {
                    all.insert(shader.source().to_owned(), shader);
                }
            }
            let all: Vec<_> = all.into_values().collect();
            let count = axiom_game::desktop::prepare_shaders(&shaders, &all)?;
            println!("AXIOM shaders prepared: {count}");
            Ok(())
        }
        _ => Err(Error(
            "usage: axiom-player [--verify | --prepare-shaders]".into(),
        )),
    }
}
