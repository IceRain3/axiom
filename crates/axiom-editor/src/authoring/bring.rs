//! Files from outside of the project, dropped on the editor's window: they
//! are copied into a folder, or a model is copied, imported and placed in the
//! scene. The work is done on a thread of its own; the sources are only read,
//! and nothing in the project is overwritten. Only the editor itself handles
//! these paths, plugins never see them.
use super::files::{self, MAX_COPY_DEPTH, MAX_COPY_ENTRIES};
use super::models::{self, Imported};
use crate::shell::{LogLevel, ProjectSession};
use axiom_core::{Error, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;

/// Where models dropped into the scene are kept.
const MODELS: &str = "Models";
/// Models of a folder that are placed in the scene at once.
const MOST_PLACED: usize = 32;

/// Where files were dropped.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// A folder of the project.
    Folder(String),
    /// A point of the scene.
    Scene([f32; 3]),
}

#[derive(Default)]
struct Brought {
    /// New files and folders, by their paths in the project.
    files: Vec<String>,
    models: Vec<Imported>,
    /// Prefabs to place.
    placed: Vec<String>,
    warnings: Vec<String>,
}

/// Files on their way into the project.
pub(crate) struct Bringing {
    result: Mutex<Receiver<Result<Brought>>>,
    place: Place,
    generation: u64,
}

fn io(path: &Path, error: std::io::Error) -> Error {
    Error(format!("{}: {error}", path.display()))
}

/// Entries of a folder with all in it, and how deep it goes. Counting stops
/// a little past the limits.
fn measure(path: &Path, depth: usize, entries: &mut usize, deepest: &mut usize) -> Result<()> {
    *deepest = (*deepest).max(depth);
    if *deepest > MAX_COPY_DEPTH * 4 || *entries > MAX_COPY_ENTRIES * 50 {
        return Ok(());
    }
    for entry in std::fs::read_dir(path).map_err(|error| io(path, error))? {
        let entry = entry.map_err(|error| io(path, error))?;
        *entries += 1;
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            measure(&entry.path(), depth + 1, entries, deepest)?;
        }
    }
    Ok(())
}

struct Copying<'a> {
    root: &'a Path,
    /// The folder of the project they go to, and its path in it.
    dir: PathBuf,
    folder: String,
    out: Brought,
}

impl Copying<'_> {
    fn warn(&mut self, text: String) {
        self.out.warnings.push(text);
    }

    /// Copy to a name nobody has; a copy that broke off is not left behind.
    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        use std::io::Write;
        let within = to.parent().unwrap_or(&self.dir);
        let half = within.join(format!(".coming-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&half);
        let _ = std::fs::remove_file(&half);
        let copied = if from.is_dir() {
            files::copy_dir(from, &half, 0, &mut 0)
        } else {
            let read = std::fs::File::open(from).map_err(|error| io(from, error));
            read.and_then(|mut read| {
                let mut write = std::fs::File::create(&half).map_err(|error| io(to, error))?;
                std::io::copy(&mut read, &mut write).map_err(|error| io(from, error))?;
                write.flush().map_err(|error| io(to, error))
            })
        };
        // Somebody may have made one of that name meanwhile.
        let done = copied.and_then(|()| match std::fs::symlink_metadata(to) {
            Ok(_) => Err(Error(format!("{} already exists", to.display()))),
            Err(_) => std::fs::rename(&half, to).map_err(|error| io(to, error)),
        });
        if done.is_err() {
            let _ = std::fs::remove_dir_all(&half);
            let _ = std::fs::remove_file(&half);
        }
        done
    }

    /// A free name; for a model its prefab and folder have to be free too.
    fn free_name(&self, name: &str) -> Result<String> {
        if !models::is_model(name) {
            return files::unique_name(&self.dir, name);
        }
        let (stem, extension) = files::split_extension(name);
        let taken = |name: &str| std::fs::symlink_metadata(self.dir.join(name)).is_ok();
        for number in 0..1000 {
            let stem = match number {
                0 => stem.to_owned(),
                _ => format!("{stem} {number}"),
            };
            let name = format!("{stem}{extension}");
            if !taken(&name) && !taken(&stem) && !taken(&format!("{stem}.aprefab")) {
                return Ok(name);
            }
        }
        Err(Error("too many files with this name".into()))
    }

    /// Copy one file or folder; returns its path in the project.
    fn bring(&mut self, source: &Path) -> Result<String> {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Error(format!("{} has no usable name", source.display())))?;
        let named = |error: Error| Error(format!("{name}: {}", error.0));
        files::valid_name(name).map_err(named)?;
        let meta = std::fs::symlink_metadata(source).map_err(|error| io(source, error))?;
        if meta.file_type().is_symlink() {
            return Err(Error(format!("{name}: links are not copied")));
        }
        if meta.is_dir() {
            let name = files::unique_name(&self.dir, name)?;
            self.copy(source, &self.dir.join(&name))?;
            return Ok(files::join(&self.folder, &name));
        }
        let needs = axiom_assets::companions::companions(source).map_err(named)?;
        if !needs.missing.is_empty() {
            let missing: Vec<&str> = needs.missing.iter().map(String::as_str).collect();
            let missing = missing.join(", ");
            self.warn(format!("{name}: not found beside the model: {missing}"));
        }
        let from = source.parent().unwrap_or(Path::new("."));
        // The model finds its files by their names. Where another file has
        // one of them, the model gets a folder of its own.
        let other = |file: &PathBuf| {
            let there = self.dir.join(file);
            std::fs::symlink_metadata(&there).is_ok() && !same(&from.join(file), &there)
        };
        if needs.found.iter().any(other) {
            let stem = files::split_extension(name).0;
            let folder = files::unique_name(&self.dir, stem)?;
            std::fs::create_dir(self.dir.join(&folder)).map_err(|error| io(&self.dir, error))?;
            let mut inner = Copying {
                root: self.root,
                dir: self.dir.join(&folder),
                folder: files::join(&self.folder, &folder),
                out: Brought::default(),
            };
            let brought = inner.with_companions(from, name, &needs.found);
            self.out.warnings.append(&mut inner.out.warnings);
            return brought;
        }
        self.with_companions(from, name, &needs.found)
    }

    fn with_companions(
        &mut self,
        from: &Path,
        name: &str,
        companions: &BTreeSet<PathBuf>,
    ) -> Result<String> {
        for file in companions {
            let to = self.dir.join(file);
            if std::fs::symlink_metadata(&to).is_ok() {
                continue;
            }
            if let Some(folder) = to.parent() {
                std::fs::create_dir_all(folder).map_err(|error| io(folder, error))?;
            }
            self.copy(&from.join(file), &to)?;
        }
        let new = self.free_name(name)?;
        self.copy(&from.join(name), &self.dir.join(&new))?;
        Ok(files::join(&self.folder, &new))
    }

    /// The models of a file or folder of the project.
    fn models_in(&self, path: &str, out: &mut Vec<String>) {
        let full = self.root.join(path);
        if full.is_file() {
            if models::is_model(path) && !models::is_part(self.root, path) {
                out.push(path.to_owned());
            }
            return;
        }
        let Ok(entries) = std::fs::read_dir(&full) else {
            return;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            self.models_in(&files::join(path, &name), out);
        }
    }

    /// Import a model, unless it was before, and note its prefab.
    fn place(&mut self, model: &str) {
        let known = models::prefab_path(model).filter(|path| self.root.join(path).is_file());
        if let Some(prefab) = known {
            self.out.placed.push(prefab);
            return;
        }
        match models::convert(self.root, model, Default::default()) {
            Ok(imported) => {
                self.out.placed.push(imported.prefab.clone());
                self.out.models.push(imported);
            }
            Err(error) => self.warn(format!("{model}: {}", error.0)),
        }
    }
}

/// Whether two files have the same bytes.
fn same(a: &Path, b: &Path) -> bool {
    let size = |path: &Path| std::fs::metadata(path).ok().map(|meta| meta.len());
    size(a) == size(b) && matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

fn bring_all(root: &Path, sources: &[PathBuf], folder: &str, scene: bool) -> Result<Brought> {
    let (mut entries, mut deepest) = (sources.len(), 0);
    for source in sources.iter().filter(|source| source.is_dir()) {
        measure(source, 1, &mut entries, &mut deepest)?;
    }
    if entries > MAX_COPY_ENTRIES {
        return Err(Error(format!(
            "at most {MAX_COPY_ENTRIES} files are copied at once, here are {entries}; drop them in parts"
        )));
    }
    if deepest > MAX_COPY_DEPTH {
        return Err(Error(format!(
            "folders within folders are copied {MAX_COPY_DEPTH} deep, here they are {deepest}; drop an inner folder by itself"
        )));
    }
    let dir = files::resolve(root, folder, true)?;
    let mut copying = Copying {
        root,
        dir,
        folder: folder.to_owned(),
        out: Brought::default(),
    };
    // Files a model among them takes along are not copied a second time.
    let mut taken: BTreeSet<PathBuf> = BTreeSet::new();
    for source in sources.iter().filter(|source| source.is_file()) {
        if let Ok(needs) = axiom_assets::companions::companions(source) {
            let from = source.parent().unwrap_or(Path::new("."));
            taken.extend(needs.found.iter().map(|file| from.join(file)));
        }
    }
    for source in sources.iter().filter(|source| !taken.contains(*source)) {
        let shown = source.file_name().unwrap_or_default().to_string_lossy();
        let inside = source.canonicalize().ok();
        let inside = inside.filter(|path| path.starts_with(root));
        let path = match inside {
            Some(inside) if scene => files::relative(root, &inside),
            Some(_) => {
                copying.warn(format!("{shown}: already in the project"));
                continue;
            }
            None if scene && source.is_file() && !models::is_model(&shown) => {
                copying.warn(format!("{shown}: models are dropped into the scene; drop other files on the Project window"));
                continue;
            }
            None => match copying.bring(source) {
                Ok(path) => {
                    copying.out.files.push(path.clone());
                    path
                }
                Err(error) => {
                    copying.warn(error.0);
                    continue;
                }
            },
        };
        if scene {
            let mut found = Vec::new();
            copying.models_in(&path, &mut found);
            if found.is_empty() {
                copying.warn(format!("{shown}: there are no models in it"));
            } else if found.len() + copying.out.placed.len() > MOST_PLACED {
                copying.warn(format!(
                    "{shown}: at most {MOST_PLACED} models are placed at once, here are {}; they are only copied",
                    found.len()
                ));
            } else {
                found.iter().for_each(|model| copying.place(model));
            }
        }
    }
    Ok(copying.out)
}

/// Begin to bring files into the project. [`poll`] ends it.
pub fn start(session: &mut ProjectSession, sources: Vec<PathBuf>, place: Place) -> Result<()> {
    if session.bringing.is_some() {
        return Err(Error(
            "other files are being copied; drop these again after that".into(),
        ));
    }
    let scene = matches!(place, Place::Scene(_));
    if scene && session.is_playing() {
        return Err(Error("stop the game to put models into the scene".into()));
    }
    let folder = match &place {
        Place::Folder(folder) => folder.clone(),
        Place::Scene(_) => {
            let models = session.root().join(MODELS);
            std::fs::create_dir_all(&models).map_err(|error| io(&models, error))?;
            MODELS.to_owned()
        }
    };
    files::folder(session, &folder)?;
    let root = session.root().to_path_buf();
    let (sender, result) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("axiom-files".into())
        .spawn(move || {
            let _ = sender.send(bring_all(&root, &sources, &folder, scene));
        })
        .map_err(|error| Error(format!("copying needs a thread: {error}")))?;
    session.bringing = Some(Bringing {
        result: Mutex::new(result),
        place,
        generation: session.document_generation(),
    });
    Ok(())
}

/// Take the files in that have come. True when there was something.
pub fn poll(session: &mut ProjectSession) -> bool {
    let Some(bringing) = &session.bringing else {
        return false;
    };
    let received = match bringing.result.lock() {
        Ok(result) => result.try_recv(),
        Err(_) => Err(TryRecvError::Disconnected),
    };
    let result = match received {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => Err(Error("copying stopped unexpectedly".into())),
    };
    let bringing = session.bringing.take().expect("checked above");
    session.files_changed();
    let mut warnings = Vec::new();
    match result {
        Err(error) => warnings.push(error.0),
        Ok(brought) => {
            warnings.extend(brought.warnings);
            for model in brought.models {
                model.tell(session);
            }
            if !brought.files.is_empty() {
                let text = format!("copied into the project: {}", brought.files.join(", "));
                session.log(LogLevel::Info, "files", text, None, None);
            }
            if let Place::Scene(at) = bringing.place {
                if bringing.generation != session.document_generation() || session.is_playing() {
                    warnings.push(
                        "the scene is another one now: the models are in the project, drag them from there"
                            .into(),
                    );
                } else {
                    // One step back takes all of them away.
                    session.begin_edit_group();
                    for prefab in brought.placed {
                        let placed = super::prefabs::instantiate(session, &prefab, None, Some(at));
                        if let Err(error) = placed {
                            warnings.push(format!("{prefab}: {}", error.0));
                        }
                    }
                    session.end_edit_group();
                }
            } else if let [file] = &brought.files[..] {
                let _ = session.select_file(Path::new(file));
            }
        }
    }
    for warning in warnings {
        session.log(LogLevel::Warning, "files", warning, None, None);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUBE: &str = "mtllib c.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nf 1/1 2/1 3/1\n";

    struct Bench {
        folder: PathBuf,
        session: ProjectSession,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir();
            let folder = folder.join(format!("axiom-bring-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(folder.join("project")).unwrap();
            let folder = folder.canonicalize().unwrap();
            let session = ProjectSession::new(&folder.join("project")).unwrap();
            Self { folder, session }
        }

        fn write(&self, path: &str, text: &str) -> PathBuf {
            let path = self.folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        fn read(&self, path: &str) -> String {
            let path = self.folder.join("project").join(path);
            std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{}", path.display()))
        }

        /// Bring files in and wait; the last messages of the Console.
        fn bring(&mut self, files: &[PathBuf], place: Place) -> Vec<String> {
            let before = self.session.console().count();
            start(&mut self.session, files.to_vec(), place).unwrap();
            let began = std::time::Instant::now();
            while !poll(&mut self.session) {
                assert!(began.elapsed().as_secs() < 60);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let entries = self.session.console().skip(before);
            entries.map(|entry| entry.text.clone()).collect()
        }
    }

    #[test]
    fn files_and_folders_are_copied_under_free_names() {
        let mut bench = Bench::new("copy");
        let sound = bench.write("out/a.ogg", "new");
        bench.write("project/Audio/a.ogg", "old");
        bench.write("out/Pack/deep/b.txt", "b");
        let pack = bench.folder.join("out/Pack");
        let audio = || Place::Folder("Audio".into());
        bench.bring(&[sound.clone(), pack.clone()], audio());
        bench.bring(&[pack], audio());
        assert_eq!(bench.read("Audio/a.ogg"), "old");
        assert_eq!(bench.read("Audio/a 1.ogg"), "new");
        assert_eq!(bench.read("Audio/Pack/deep/b.txt"), "b");
        assert_eq!(bench.read("Audio/Pack 1/deep/b.txt"), "b");
        assert_eq!(std::fs::read_to_string(&sound).unwrap(), "new");
        // One that is there already, and one that is not there at all.
        let own = bench.folder.join("project/Audio/a.ogg");
        let told = bench.bring(&[own, bench.folder.join("none.png")], audio());
        assert!(told[0].contains("already in the project"), "{told:?}");
        assert!(told[1].contains("none.png"), "{told:?}");
        let names = std::fs::read_dir(bench.folder.join("project/Audio")).unwrap();
        assert_eq!(names.count(), 4, "nothing half done is left");
        let nowhere = Place::Folder("Nowhere".into());
        assert!(start(&mut bench.session, vec![sound], nowhere).is_err());
    }

    #[test]
    fn models_bring_their_files_and_tell_what_is_missing() {
        let mut bench = Bench::new("companions");
        let model = bench.write("out/c.obj", CUBE);
        let library = bench.write(
            "out/c.mtl",
            "newmtl m\nmap_Kd tex/c.png\nmap_Bump lost.png\n",
        );
        bench.write("out/tex/c.png", "picture");
        let models = || Place::Folder("".into());
        let told = bench.bring(&[model.clone(), library.clone()], models());
        assert!(
            told[1].contains("c.obj") && told[1].contains("lost.png"),
            "{told:?}"
        );
        assert_eq!(bench.read("tex/c.png"), "picture");
        assert!(bench.read("c.mtl").contains("newmtl m"));
        assert!(
            !bench.folder.join("project/c 1.mtl").exists(),
            "it came with the model"
        );
        // The same model again shares the files; another one has its own.
        bench.bring(std::slice::from_ref(&model), models());
        assert_eq!(bench.read("c 1.obj"), CUBE);
        bench.write("out/tex/c.png", "another picture");
        bench.bring(&[model], models());
        assert_eq!(bench.read("tex/c.png"), "picture");
        assert_eq!(bench.read("c/tex/c.png"), "another picture");
        assert_eq!(bench.read("c/c.obj"), CUBE);
    }

    #[test]
    fn limits_name_what_there_is() {
        let mut bench = Bench::new("limits");
        for number in 0..MAX_COPY_ENTRIES {
            bench.write(&format!("many/{number}.txt"), "");
        }
        let many = bench.folder.join("many");
        let root = || Place::Folder("".into());
        let told = bench.bring(&[many], root());
        assert!(
            told[0].contains("at most 2000") && told[0].contains("2001"),
            "{told:?}"
        );
        let deep = vec!["d"; 20].join("/");
        bench.write(&format!("deep/{deep}/a.txt"), "");
        let told = bench.bring(&[bench.folder.join("deep")], root());
        assert!(
            told[0].contains("16 deep") && told[0].contains("21"),
            "{told:?}"
        );
        assert!(!bench.folder.join("project/deep").exists());
    }

    #[test]
    fn models_dropped_into_the_scene_are_imported_and_placed() {
        let mut bench = Bench::new("scene");
        let glb = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf");
        let mut found: Vec<PathBuf> = std::fs::read_dir(&glb)
            .map(|all| all.flatten().map(|entry| entry.path()).collect())
            .unwrap_or_default();
        found.retain(|path| models::is_model(&path.to_string_lossy()));
        found.sort();
        let model = found.first().expect("a model to test with").clone();
        let text = bench.write("out/read.txt", "");
        let at = [3.0, 1.0, -2.0];
        let told = bench.bring(&[model.clone(), text], Place::Scene(at));
        assert!(
            told.iter().any(|text| text.contains("read.txt")),
            "{told:?}"
        );
        let nodes = &bench.session.project().scene.nodes;
        let root = nodes.iter().find(|node| node.parent.is_none()).unwrap();
        assert_eq!(root.transform.translation, at);
        let name = model.file_name().unwrap().to_str().unwrap();
        let there = bench.folder.join("project/Models").join(name);
        assert!(there.is_file());
        // From the project itself it is only placed. One step back each.
        bench.bring(&[there], Place::Scene([0.0; 3]));
        let files = std::fs::read_dir(bench.folder.join("project/Models")).unwrap();
        assert_eq!(files.count(), 3, "the model, its folder and its prefab");
        assert!(bench.session.undo().unwrap() && bench.session.undo().unwrap());
        assert!(bench.session.project().scene.nodes.is_empty());
    }
}
