//! Explicit host-side build of an immutable authoring snapshot.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_assets::{builtin::Primitive, AssetStore};
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use axiom_project::{GluedPath, Project};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

pub const BUILDER_ROLE: &str = "builder";
pub const BUILDER_REVISION: u32 = 1;
pub static BUILDER_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

#[derive(Clone, Copy)]
pub struct BuilderDriver {
    pub start: fn(&ProjectSession) -> Result<BuildJob>,
}

pub struct BuildJob {
    pub result: Receiver<Result<PathBuf>>,
    /// Places in scripts whose files the build may lack; told before the
    /// result.
    pub warnings: Receiver<Vec<GluedPath>>,
}

pub struct SystemBuilder;
impl Plugin for SystemBuilder {
    fn name(&self) -> &'static str {
        BUILDER_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(BuilderDriver { start })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemBuilder,
        BUILDER_REVISION,
        "system_builder",
        1,
        &BUILDER_REQUIREMENTS,
    )
}

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

fn start(session: &ProjectSession) -> Result<BuildJob> {
    let project = session.project().clone();
    let root = session.root().to_path_buf();
    let options = session.project_settings()?.build;
    let (sender, result) = mpsc::channel();
    let (warn, warnings) = mpsc::channel();
    std::thread::Builder::new()
        .name("axiom-build".into())
        .spawn(move || {
            let _ = sender.send(build(&project, &root, &options, &warn));
        })
        .map_err(io)?;
    Ok(BuildJob { result, warnings })
}

/// The files a scene needs, by path in the asset root.
fn dependencies(
    project: &Project,
    root: &Path,
    more: &BTreeSet<String>,
) -> Result<BTreeSet<PathBuf>> {
    let mut store = AssetStore::default();
    let mut paths = BTreeSet::new();
    for manifest in project.visual.materials.keys() {
        let path = Path::new(manifest);
        if Primitive::from_path(path).is_some() {
            continue;
        }
        let id = store.load(root, path)?;
        let asset = store.get(id)?;
        paths.insert(path.to_path_buf());
        paths.insert(PathBuf::from(&asset.material.mesh));
        paths.insert(PathBuf::from(&asset.material.texture));
        if let Some(normal) = &asset.material.normal_map {
            paths.insert(PathBuf::from(&normal.texture));
        }
        let shapes = asset.material.shapes.iter();
        paths.extend(asset.material.skin.iter().chain(shapes).map(PathBuf::from));
    }
    for clip in project.animators.clip_paths() {
        paths.insert(PathBuf::from(clip));
        paths.extend(axiom_project::clip_avatar(root, clip).map(PathBuf::from));
    }
    paths.extend(project.animators.avatar_paths().map(PathBuf::from));
    paths.extend(project.animators.controller_paths().map(PathBuf::from));
    for material in project.surfaces.materials.values() {
        paths.extend(material.dependencies().map(PathBuf::from));
    }
    for (_, path) in project.script_paths() {
        paths.insert(PathBuf::from(path));
    }
    for clip in project.audio.clips() {
        paths.insert(PathBuf::from(clip));
    }
    // Prefabs scripts create are loaded again when the game starts.
    paths.extend(project.pools.iter().map(|pool| PathBuf::from(&pool.path)));
    let files = project.resource_files_with(root, more)?;
    paths.extend(files.into_iter().map(PathBuf::from));
    Ok(paths)
}

/// Letters of the name of a game that go into that of its folder: Windows
/// takes no paths of any length.
const FOLDER_NAME: usize = 40;

/// Make a folder for a build that tells the game and the time, such as
/// `game-Депо 9-28.12.2026-14-35`. Another one of the same minute gets a
/// number; what is there is never touched.
fn new_folder(builds: &Path, product: &str, time: &str) -> Result<PathBuf> {
    let safe = |c: char| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        c if c.is_control() => '_',
        c => c,
    };
    let name: String = product.trim().chars().take(FOLDER_NAME).map(safe).collect();
    let name = match name.trim_end_matches([' ', '.']) {
        "" => "Game",
        name => name,
    };
    for number in 1..10_000 {
        let folder = match number {
            1 => format!("game-{name}-{time}"),
            _ => format!("game-{name}-{time}-{number}"),
        };
        let folder = builds.join(folder);
        match std::fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Error(format!("{}: {error}", folder.display()))),
        }
    }
    Err(Error(format!(
        "{} has too many builds of this minute; delete some",
        builds.display()
    )))
}

/// Whether a script among the files of a game gives actions other keys.
fn lets_choose_keys(directory: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return lets_choose_keys(&path);
        }
        path.extension().is_some_and(|kind| kind == "rhai")
            && std::fs::read_to_string(&path)
                .is_ok_and(|text| text.contains("set_bindings") || text.contains("listen_key"))
    })
}

/// Texts of licences that go with the files of a game: those in the same
/// folders as the files and in the folders above, such as
/// `Fonts/Inter-OFL.txt` with `Fonts/Inter.ttf`.
fn licences(root: &Path, files: &BTreeSet<PathBuf>) -> Result<Vec<PathBuf>> {
    const SIGNS: [&str; 6] = [
        "license",
        "licence",
        "ofl",
        "copying",
        "copyright",
        "notice",
    ];
    let folders: BTreeSet<&Path> = files
        .iter()
        .flat_map(|file| file.ancestors().skip(1))
        .collect();
    let mut found = Vec::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else {
            continue;
        };
        for entry in entries {
            let entry = entry.map_err(io)?;
            let name = entry.file_name();
            let Some(name) = name.to_str().map(str::to_lowercase) else {
                continue;
            };
            let (stem, extension) = name.rsplit_once('.').unwrap_or((&name, ""));
            let mut words = stem.split(|c: char| !c.is_alphanumeric());
            let licence = words.any(|word| SIGNS.contains(&word))
                && ["", "txt", "md", "html", "pdf", "rtf"].contains(&extension);
            let plain = entry.file_type().is_ok_and(|kind| kind.is_file());
            let small = entry.metadata().is_ok_and(|meta| meta.len() <= 4 << 20);
            if licence && plain && small {
                found.push(folder.join(entry.file_name()));
            }
        }
    }
    Ok(found)
}

/// Copy the validated asset dependencies and the folders the project names;
/// no other directory. Tells where scripts put paths together.
#[cfg(test)]
pub(crate) fn stage(project: &Project, root: &Path, directory: &Path) -> Result<Vec<GluedPath>> {
    stage_with(project, root, directory, None)
}

/// The same; packed pictures are taken from a folder and kept there for the
/// next build.
fn stage_with(
    project: &Project,
    root: &Path,
    directory: &Path,
    packed: Option<&Path>,
) -> Result<Vec<GluedPath>> {
    let settings = axiom_project::ProjectSettings::load(root)?;
    let input = settings.compile_input()?;
    let root = root.canonicalize().map_err(io)?;
    // This scene and those its scripts go on to, each with the prefabs it
    // creates.
    let mut scenes = project.linked_scenes(&root)?;
    let folders = &settings.build.folders;
    let whole = Project::folder_files(&root, folders)?;
    for path in whole.iter().filter(|path| path.ends_with(".ascene")) {
        let scene = Project::load_named_scene(&root, path)?;
        scenes.extend(scene.linked_scenes(&root)?);
        scenes.insert(path.clone(), scene);
    }
    let mut paths = BTreeSet::new();
    for (name, scene) in std::iter::once(("this scene", project))
        .chain(scenes.iter().map(|(name, scene)| (name.as_str(), scene)))
    {
        let checked = (|| {
            let playable = scene.for_build(&root)?;
            // The game would go on without them, but nobody wants to ship it.
            if !playable.broken.is_empty() {
                return Err(Error(playable.broken.join("; ")));
            }
            let playable = playable.project;
            let mut runtime = playable.start_project_game(&root, &input)?;
            runtime.shutdown()?;
            dependencies(&playable, &root, &whole)
        })();
        paths.extend(checked.map_err(|error| Error(format!("{name}: {error}")))?);
    }
    paths.extend(scenes.keys().map(PathBuf::from));
    let named = paths
        .iter()
        .filter_map(|path| Some(path.to_str()?.to_owned()));
    let glued = Project::glued_paths(&root, &named.collect(), folders)?;
    paths.extend(licences(&root, &paths)?);
    let dest = directory.join("assets");
    std::fs::create_dir(&dest).map_err(io)?;
    for path in &paths {
        if path.as_os_str().is_empty()
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
        {
            return Err(Error("invalid package resource path".into()));
        }
        let source = root.join(path).canonicalize().map_err(io)?;
        if !source.starts_with(&root) || !source.is_file() {
            return Err(Error("package resource escapes asset root".into()));
        }
        let output = dest.join(path);
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::copy(source, output).map_err(io)?;
    }
    for (name, scene) in &scenes {
        // One whose prefabs were edited since it was saved goes as it is now:
        // the prefabs themselves may stay behind.
        let file = dest.join(name);
        if Project::load(&file)?.prefab_links != scene.prefab_links {
            let checked = scene.validate_assets(&dest)?;
            scene.save(&file, &checked)?;
        }
    }
    // The validated settings, rewritten (not copied) into the package.
    settings.save(&dest)?;
    for scene in std::iter::once(project).chain(scenes.values()) {
        let playable = scene.for_build(&dest)?.project;
        playable.validate_images()?;
        let mut packaged = playable.start_project_game(&dest, &input)?;
        packaged.advance(axiom_game::FIXED_DT)?;
        packaged.shutdown()?;
    }
    let validated = project.validate_assets(&dest)?;
    let own = directory.join("project.ascene");
    project.save_new(&own, &validated)?;
    // Last, so that all before looked at the pictures themselves.
    let mut pictures = BTreeSet::new();
    let named = paths.iter().map(|path| dest.join(path));
    for file in named.chain([own]) {
        let extension = file.extension().and_then(|own| own.to_str());
        if matches!(extension, Some("ascene" | "aprefab" | "amat" | "json")) {
            // Some other .json may be anything.
            let value = std::fs::read(&file).map_err(io)?;
            if let Ok(value) = serde_json::from_slice(&value) {
                axiom_assets::packed::meanings(&value, &mut pictures);
            }
        }
    }
    axiom_assets::packed::write_beside(&dest, &pictures, packed)?;
    Ok(glued)
}

/// A log for a person: the lines that name the reason first, then the end.
fn failure(log: &str) -> String {
    const LINES: usize = 12;
    // A linker's whole command line is one of them.
    let short = |line: &str| {
        let line = line.trim();
        match line.char_indices().nth(400) {
            Some((end, _)) => format!("{}…", &line[..end]),
            None => line.to_owned(),
        }
    };
    let names = |line: &str| {
        let line = line.trim_start();
        let step = ["Compiling ", "Checking ", "Downloading ", "Downloaded "];
        if step.iter().any(|step| line.starts_with(step)) {
            return false;
        }
        let mut words = line.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
        words.any(|word| ["error", "panicked"].contains(&word.to_lowercase().as_str()))
    };
    let mut reasons: Vec<String> = Vec::new();
    for line in log.lines().filter(|line| names(line)).map(short) {
        if !reasons.contains(&line) {
            reasons.push(line);
        }
    }
    // The code of a linker says more than that something failed.
    reasons.sort_by_key(|line| !line.contains("LNK"));
    reasons.truncate(LINES);
    let from = log.char_indices().rev().nth(3999).map_or(0, |(at, _)| at);
    let end = log[from..].trim();
    if reasons.is_empty() {
        return end.to_owned();
    }
    format!("{}\n\n…\n{end}", reasons.join("\n"))
}

/// Whether a build may have failed because a path is too long for the
/// tools of Windows.
pub(crate) fn path_too_long(error: &str) -> bool {
    [
        "LNK1181",
        "LNK1104",
        "os error 206",
        "File name too long",
        "filename or extension is too long",
    ]
    .iter()
    .any(|sign| error.contains(sign))
}

fn run_command(command: &mut Command, label: &str) -> Result<()> {
    let output = command.output().map_err(io)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let log = failure(&format!("{stdout}\n{stderr}"));
        return Err(Error(format!("{label}: {}\n{log}", output.status)));
    }
    Ok(())
}

fn build(
    project: &Project,
    root: &Path,
    options: &axiom_project::BuildSettings,
    warn: &mpsc::Sender<Vec<GluedPath>>,
) -> Result<PathBuf> {
    // Trusted engine source tree, never a command or manifest chosen by the project.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .map_err(io)?;
    let builds = workspace.join("builds");
    std::fs::create_dir_all(&builds).map_err(io)?;
    let product = axiom_project::ProjectSettings::load(root)?.product_name;
    let directory = new_folder(&builds, &product, &axiom_game::app::time_for_name())?;
    let result = (|| {
        let target = workspace.join("target");
        let glued = stage_with(project, root, &directory, Some(&target.join("pictures")))?;
        // Whoever started it may not listen any more.
        let _ = warn.send(glued);
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        // Gamepads come in when an action is bound to one or the player may
        // choose keys (on Linux they need the libudev development package).
        let pads = axiom_project::ProjectSettings::load(root).is_ok_and(|settings| {
            settings.input.iter().any(|action| {
                action
                    .negative
                    .iter()
                    .chain(&action.positive)
                    .any(|key| axiom_project::PAD_NAMES.contains(&key.as_str()))
            })
        }) || lets_choose_keys(&directory);
        let features = match (options.sound, pads) {
            (true, true) => "desktop-audio,desktop-gamepad",
            (true, false) => "desktop-audio",
            (false, true) => "desktop-gamepad",
            (false, false) => "desktop",
        };
        let mut command = Command::new(cargo);
        command.current_dir(&workspace).args([
            "build",
            "--locked",
            "--offline",
            "-p",
            "axiom-project",
            "--features",
            features,
            "--bin",
            "axiom-player",
        ]);
        if !options.development {
            command.arg("--release");
        }
        run_command(
            command.arg("--target-dir").arg(&target),
            "player build failed",
        )?;
        let profile = if options.development {
            "debug"
        } else {
            "release"
        };
        let binary = if cfg!(windows) {
            "axiom-player.exe"
        } else {
            "axiom-player"
        };
        let name = axiom_project::ProjectSettings::load(root)?.executable_name();
        let executable = directory.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name
        });
        std::fs::copy(target.join(profile).join(binary), &executable).map_err(io)?;
        for license in ["LICENSE-MIT", "LICENSE-APACHE"] {
            std::fs::copy(workspace.join(license), directory.join(license)).map_err(io)?;
        }
        run_command(
            Command::new(&executable)
                .current_dir(&directory)
                .arg("--verify"),
            "package verification failed",
        )?;
        // Without a graphics card, or where the graphics API keeps its own,
        // the game compiles its shaders itself.
        let _ = Command::new(&executable)
            .current_dir(&directory)
            .arg("--prepare-shaders")
            .output();
        Ok(executable)
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&directory);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_builds_tell_the_game_and_the_time() {
        let builds = std::env::temp_dir().join(format!("axiom-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&builds);
        std::fs::create_dir_all(builds.join("game-4711-1766900000000000000")).unwrap();
        let time = "28.12.2026-14-35";
        let make = |product: &str| {
            let folder = new_folder(&builds, product, time).unwrap();
            assert!(folder.is_dir() && folder.parent() == Some(&*builds));
            folder.file_name().unwrap().to_str().unwrap().to_owned()
        };
        assert_eq!(make("Депо 9"), "game-Депо 9-28.12.2026-14-35");
        std::fs::write(builds.join("game-Депо 9-28.12.2026-14-35/save"), "old").unwrap();
        // Two more in the same minute; the first is as it was.
        assert_eq!(make("Депо 9"), "game-Депо 9-28.12.2026-14-35-2");
        assert_eq!(make("Депо 9"), "game-Депо 9-28.12.2026-14-35-3");
        assert!(builds.join("game-Депо 9-28.12.2026-14-35/save").is_file());
        assert_eq!(
            make(r#"Who? "Me": <A/B\C|D>*"#),
            "game-Who_ _Me__ _A_B_C_D__-28.12.2026-14-35"
        );
        assert_eq!(make("../.."), "game-.._-28.12.2026-14-35");
        assert_eq!(make(" . "), "game-Game-28.12.2026-14-35");
        let long = make(&"Щ".repeat(64));
        assert_eq!(long, format!("game-{}-{time}", "Щ".repeat(40)));
        // The folder of an old build is none of this.
        assert!(builds.join("game-4711-1766900000000000000").is_dir());
        let now = axiom_game::app::time_for_name();
        assert_eq!(now.len(), time.len());
        assert!(now
            .chars()
            .zip(time.chars())
            .all(|(a, b)| { a.is_ascii_digit() && b.is_ascii_digit() || a == b }));
        std::fs::remove_dir_all(&builds).unwrap();
        assert!(new_folder(&builds, "Game", time).is_err());
    }

    /// The licence of a font asks for its text beside it.
    #[test]
    fn licences_go_with_the_files_beside_them() {
        let root = std::env::temp_dir().join(format!("axiom-licences-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in [
            "Fonts/Inter.ttf",
            "Fonts/Inter-OFL.txt",
            "Fonts/notes.txt",
            "Fonts/shuffle.txt",
            "Models/Town/house.json",
            "Models/LICENSE",
            "Models/license.md",
            "Models/Unused/COPYING.txt",
            "Copyright (c).txt",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "text").unwrap();
        }
        let files = ["Fonts/Inter.ttf", "Models/Town/house.json"].map(PathBuf::from);
        let mut found = licences(&root, &files.into()).unwrap();
        found.sort();
        let wanted = [
            "Copyright (c).txt",
            "Fonts/Inter-OFL.txt",
            "Models/LICENSE",
            "Models/license.md",
        ];
        assert_eq!(found, wanted.map(PathBuf::from));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_failed_build_tells_the_reason_first() {
        let noise = "   Compiling error-chain v0.12\n   Compiling glam v0.29\n".repeat(200);
        let log = format!(
            "{noise}error: linking with `link.exe` failed: exit code: 1181\n  |\n  = note: \"C:\\\\link.exe\" {}\n  = note: LINK : fatal error LNK1181: cannot open input file 'C:\\\\very\\\\long.o'\n\nerror: could not compile `axiom-project` (bin \"axiom-player\") due to 1 previous error\n",
            "\"x.o\" ".repeat(3000)
        );
        let text = failure(&log);
        let lines: Vec<&str> = text.lines().take(3).collect();
        assert!(lines[0].contains("LNK1181"), "{text}");
        assert!(lines[1].starts_with("error: linking with"));
        assert!(text.chars().count() < 10_000);
        assert!(path_too_long(&text));
        // Of a script or the engine itself, and one that names nothing.
        let text = failure(&format!("{noise}error[E0425]: cannot find value `x`\n"));
        assert!(text.starts_with("error[E0425]") && !path_too_long(&text));
        assert_eq!(failure("killed\n"), "killed");
        assert!(failure(&"ж".repeat(9000)).chars().count() == 4000);
    }

    #[test]
    fn package_stages_empty_and_rule_free_cube_projects() {
        use crate::object_catalog::ObjectType;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut session = ProjectSession::new(&root).unwrap();
        let directory =
            std::env::temp_dir().join(format!("axiom-builder-neutral-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        for name in ["empty", "cube"] {
            if name == "cube" {
                session.request_add_object(None);
                let request = session.take_add_request().unwrap();
                session
                    .add_object(request, ObjectType::Mesh(Primitive::Cube))
                    .unwrap();
            }
            let package = directory.join(name);
            std::fs::create_dir(&package).unwrap();
            stage(session.project(), &root, &package).unwrap();
            let loaded = Project::load(&package.join("project.ascene")).unwrap();
            assert!(loaded.rules.is_none());
            assert_eq!(
                axiom_project::ProjectSettings::load(&package.join("assets")).unwrap(),
                axiom_project::ProjectSettings::default()
            );
            assert!(package
                .join("assets")
                .join(axiom_project::SETTINGS_FILE)
                .is_file());
            assert_eq!(loaded.scene, session.project().scene);
            let mut runtime = loaded.start_portable_game(&package.join("assets")).unwrap();
            runtime.advance(axiom_game::FIXED_DT).unwrap();
            assert_eq!(
                runtime.game().render_objects().count(),
                usize::from(name == "cube")
            );
            runtime.shutdown().unwrap();
        }
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn package_includes_material_textures_and_shader() {
        use axiom_assets::surfaces::{SurfaceMaterial, SurfaceShader};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        let node = project
            .scene
            .nodes
            .iter()
            .find(|node| node.asset.is_some())
            .unwrap()
            .id;
        let material = SurfaceMaterial {
            shader: SurfaceShader::Custom,
            custom_shader: Some("shaders/toon.wgsl".into()),
            metallic_map: Some("textures/checker.ppm".into()),
            ..Default::default()
        };
        let project = project
            .stage_new_material(node, "Toon".into(), material)
            .unwrap();
        let directory =
            std::env::temp_dir().join(format!("axiom-surface-package-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let result = stage(&project, &root, &directory);
        assert!(directory.join("assets/shaders/toon.wgsl").is_file());
        assert!(directory.join("assets/textures/checker.ppm").is_file());
        std::fs::remove_dir_all(directory).unwrap();
        result.unwrap();
    }

    /// Graphics cards take pictures in blocks: a build makes them.
    #[test]
    fn package_has_packed_pictures_beside_the_large_ones() {
        use axiom_assets::packed::{beside, Meaning, Packed};
        use axiom_assets::surfaces::{SurfaceMaterial, SurfaceShader};
        let base = std::env::temp_dir().join(format!("axiom-blocks-{}", std::process::id()));
        let root = base.join("project");
        std::fs::create_dir_all(&root).unwrap();
        for (name, side) in [("wall.png", 256), ("lean.png", 128), ("dot.png", 16)] {
            let image = image::RgbaImage::from_pixel(side, side, image::Rgba([90, 120, 255, 255]));
            image.save(root.join(name)).unwrap();
        }
        let mut session = ProjectSession::new(&root).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        let cube = crate::object_catalog::ObjectType::Mesh(Primitive::Cube);
        session.add_object(request, cube).unwrap();
        let node = session.selected().unwrap();
        let material = SurfaceMaterial {
            shader: SurfaceShader::Standard,
            albedo: Some("wall.png".into()),
            normal: Some("lean.png".into()),
            emissive_map: Some("dot.png".into()),
            ..Default::default()
        };
        let project = session.project();
        let project = project
            .stage_new_material(node, "Wall".into(), material)
            .unwrap();
        let directory = base.join("game");
        std::fs::create_dir(&directory).unwrap();
        let kept = base.join("kept");
        stage_with(&project, &root, &directory, Some(&kept)).unwrap();
        let assets = directory.join("assets");
        let wall = beside(&assets.join("wall.png"), Meaning::Colors);
        assert_eq!(Packed::size_of(&wall).unwrap(), [256, 256]);
        assert!(beside(&assets.join("lean.png"), Meaning::Normals).is_file());
        assert!(!beside(&assets.join("dot.png"), Meaning::Colors).exists());
        assert!(
            assets.join("wall.png").is_file(),
            "for cards without blocks"
        );
        // The project itself has none.
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 3);
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 2);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// A script that puts a path together is told of, until the folder goes
    /// into the game whole.
    #[test]
    fn package_tells_of_glued_paths_and_takes_whole_folders() {
        use crate::object_catalog::ObjectType;
        let base = std::env::temp_dir().join(format!("axiom-glue-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("assets");
        let write = |path: &str, text: &str| {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write(
            "Scripts/Gun.rhai",
            "fn start(ctx) {\n    let base = \"Models/gun\";\n    ctx.model = base + \"_b.json\";\n}",
        );
        write(
            "Models/Meshes/gun.obj",
            "v 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nvt 0 0\nf 1/1/1 2/1/1 3/1/1\n",
        );
        write("Textures/white.ppm", "P3 1 1 255 255 255 255");
        write(
            "Models/gun_b.json",
            r#"{"mesh":"Models/Meshes/gun.obj","texture":"Textures/white.ppm","tint":[1,1,1,1]}"#,
        );
        write("Models/.hidden", "");
        let mut session = ProjectSession::new(&root).unwrap();
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        session
            .add_object(request, ObjectType::Mesh(Primitive::Cube))
            .unwrap();
        let gun = session.selected().unwrap();
        let project = session.project();
        let project = project
            .stage_script(gun, Some("Scripts/Gun.rhai".into()))
            .unwrap();
        let package = |name: &str| {
            let package = base.join(name);
            std::fs::create_dir_all(&package).unwrap();
            let glued = stage(&project, &root, &package);
            (glued, package.join("assets"))
        };
        let (glued, files) = package("without");
        let glued = glued.unwrap();
        assert_eq!(glued.len(), 1);
        assert_eq!(
            (
                glued[0].script.as_str(),
                glued[0].line,
                glued[0].text.as_str()
            ),
            ("Scripts/Gun.rhai", 3, "_b.json")
        );
        assert!(!files.join("Models/gun_b.json").exists());
        let mut settings = axiom_project::ProjectSettings::default();
        settings.build.folders = vec!["Models".into()];
        settings.save(&root).unwrap();
        let (glued, files) = package("with");
        assert_eq!(glued.unwrap(), []);
        // With what the model leads to outside of the folder.
        for path in [
            "Models/gun_b.json",
            "Models/Meshes/gun.obj",
            "Textures/white.ppm",
        ] {
            assert!(files.join(path).is_file(), "{path}");
        }
        assert!(!files.join("Models/.hidden").exists());
        settings.build.folders = vec!["Nowhere".into()];
        settings.save(&root).unwrap();
        assert!(package("wrong").0.unwrap_err().0.contains("Nowhere"));
        settings.build.folders = vec!["../secret".into()];
        assert!(settings.save(&root).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }

    /// Script libraries, data assets and the files of components and UI
    /// documents reach the game; files nothing names do not.
    #[test]
    fn package_includes_what_scripts_and_components_name() {
        use crate::object_catalog::ObjectType;
        use axiom_project::{ScriptComponent, UiComponentKind};
        use serde_json::json;
        let base =
            std::env::temp_dir().join(format!("axiom-resources-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, package) = (base.join("assets"), base.join("package"));
        std::fs::create_dir_all(&package).unwrap();
        let write = |path: &str, text: &str| {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write("Scripts/Unit.rhai", "fn uses() { [\"Lib/Hits\"] } fn fields() { #{ stats: data(\"Stats\") } } fn start(ctx) { ctx.state.left = left(ctx.fields.stats.hp); ctx }");
        write("Lib/Hits.rhai", "fn left(hp) { hp - 1 }");
        write(
            "Scripts/Stats.rhai",
            "fn fields() { #{ hp: 5, cry: asset(\"sound\") } }",
        );
        write("Data/Orc.adata", "{\"script\": \"Scripts/Stats.rhai\", \"fields\": {\"hp\": 9, \"cry\": \"Audio/cry.wav\"}}");
        write("Audio/cry.wav", "not opened by the packager");
        write(
            "UI/Menu.uxml",
            "<UXML><Style src=\"Menu.uss\"/><Image src=\"logo.png\"/></UXML>",
        );
        write(
            "UI/Menu.uss",
            "Label { background-image: url(\"../Textures/back.png\"); }",
        );
        write("UI/logo.png", "");
        write("Textures/back.png", "");
        write("Textures/icon.png", "");
        write("Textures/unused.png", "");
        let mut session = ProjectSession::new(&root).unwrap();
        let mut add = |kind| {
            session.request_add_object(None);
            let request = session.take_add_request().unwrap();
            session.add_object(request, kind).unwrap();
            session.selected().unwrap()
        };
        let (unit, menu) = (
            add(ObjectType::Mesh(Primitive::Cube)),
            add(ObjectType::Empty),
        );
        let icon = add(ObjectType::Empty);
        let mut component = ScriptComponent::new("Scripts/Unit.rhai");
        component
            .fields
            .insert("stats".into(), json!("Data/Orc.adata"));
        let project = session
            .project()
            .stage_script(unit, Some("Scripts/Unit.rhai".into()))
            .and_then(|p| p.stage_script_slot(unit, 0, Some(component)))
            .and_then(|p| {
                p.stage_effect(
                    menu,
                    axiom_project::EffectKind::UiDocument,
                    Some(Some(json!({"source": "UI/Menu.uxml"}))),
                )
            })
            .and_then(|p| {
                p.stage_ui(
                    icon,
                    UiComponentKind::Image,
                    Some(Some(json!({"sprite": "Textures/icon.png"}))),
                )
            })
            .unwrap();
        stage(&project, &root, &package).unwrap();
        for path in [
            "Lib/Hits.rhai",
            "Data/Orc.adata",
            "Scripts/Stats.rhai",
            "Audio/cry.wav",
            "UI/Menu.uxml",
            "UI/Menu.uss",
            "UI/logo.png",
            "Textures/back.png",
            "Textures/icon.png",
        ] {
            assert!(package.join("assets").join(path).is_file(), "{path}");
        }
        assert!(!package.join("assets/Textures/unused.png").exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn package_includes_external_script_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let project = Project::load(&root.join("projects/orb-run-scripted.ascene")).unwrap();
        let directory =
            std::env::temp_dir().join(format!("axiom-script-package-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let result = stage(&project, &root, &directory);
        assert!(directory.join("assets/Scripts/orb-player.rhai").is_file());
        assert!(directory.join("assets/Scripts/orb-collect.rhai").is_file());
        assert!(directory.join("assets/Scripts/orb-exit.rhai").is_file());
        std::fs::remove_dir_all(directory).unwrap();
        result.unwrap();
    }

    #[test]
    fn package_includes_skins_and_animation_clips() {
        let root = std::env::temp_dir().join(format!("axiom-skin-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/skin.gltf");
        std::fs::copy(source, root.join("Models/skin.gltf")).unwrap();
        let mut session = crate::shell::ProjectSession::new(&root).unwrap();
        crate::authoring::models::import(&mut session, "Models/skin.gltf").unwrap();
        let prefab =
            crate::authoring::models::prefab_for(&mut session, "Models/skin.gltf").unwrap();
        crate::authoring::prefabs::instantiate(&mut session, &prefab, None, None).unwrap();
        let directory = root.join("package");
        std::fs::create_dir(&directory).unwrap();
        let result = stage(session.project(), &root, &directory);
        let staged = [
            directory.join("assets/Models/skin/skin-0.askin").is_file(),
            directory.join("assets/Models/skin/anim-0.aanim").is_file(),
            directory
                .join("assets/Models/skin/avatar.aavatar")
                .is_file(),
        ];
        std::fs::remove_dir_all(&root).unwrap();
        result.unwrap();
        assert_eq!(staged, [true; 3]);
    }

    #[test]
    fn package_preserves_edited_snapshot_and_builtin_assets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut project = Project::load(&root.join("projects/orb-run.ascene")).unwrap();
        project.scene.nodes[0].name = "Unsaved player edit".into();
        let directory =
            std::env::temp_dir().join(format!("axiom-builder-test-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let result = stage(&project, &root, &directory);
        let loaded = Project::load(&directory.join("project.ascene"));
        let _ = std::fs::remove_dir_all(&directory);
        result.unwrap();
        assert_eq!(loaded.unwrap().scene, project.scene);
    }
}
