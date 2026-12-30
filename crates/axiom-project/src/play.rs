//! The project as a game runs it: with instances of every prefab scripts
//! may create (`ctx.instantiate`) waiting out of the game. They are part
//! of the scene from the start, so every host has their meshes, lights,
//! sounds and particles ready, and creating one costs nothing.
use crate::clipboard::PasteTarget;
use crate::{Prefab, Project, ScriptComponent};
use axiom_core::{Error, Result};
use axiom_game::behaviors::{script_prefabs, MAX_POOL};
use axiom_game::{AudioLook, CameraLook, LightLook, Look, Pool};
use axiom_scene::MAX_NODES;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) use checked::let_go;

/// Whether all files of a prefab can be read, before a game depends on it.
mod checked {
    use crate::clipboard::PasteTarget;
    use crate::{Prefab, Project};
    use axiom_assets::Asset;
    use axiom_core::{Error, Result};
    use axiom_scene::{Document, Scene};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::SystemTime;

    /// A file and when it was written.
    type Stamps = Vec<(PathBuf, Option<SystemTime>)>;

    #[derive(Default)]
    struct Checked {
        /// Prefabs that were in order, while their files are as they were.
        fine: BTreeMap<PathBuf, Stamps>,
        /// Their models until the game that comes next has them: they are
        /// not read twice.
        held: Vec<Arc<Asset>>,
    }

    static CHECKED: Mutex<Checked> = Mutex::new(Checked {
        fine: BTreeMap::new(),
        held: Vec::new(),
    });

    fn checked() -> MutexGuard<'static, Checked> {
        CHECKED.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stamps(files: impl Iterator<Item = PathBuf>) -> Stamps {
        let written = |file: &PathBuf| std::fs::metadata(file).ok()?.modified().ok();
        files.map(|file| (file.clone(), written(&file))).collect()
    }

    /// The game has what it needs.
    pub(crate) fn let_go() {
        checked().held.clear();
    }

    pub(super) fn prefab(root: &Path, path: &str, prefab: &Prefab) -> Result<()> {
        let file = root.join(path);
        let known = checked().fine.get(&file).cloned();
        if known.is_some_and(|known| stamps(known.iter().map(|(file, _)| file.clone())) == known) {
            return Ok(());
        }
        let nodes = Vec::new();
        let scene = Scene::new(Document { version: 1, nodes })?;
        let mut one = Project::from_scene(root, &scene, None, None)?;
        one.paste_objects(&prefab.clip, PasteTarget::Under(None))?;
        one.settle_extras();
        let held = one.held_assets(root)?;
        one.checked_assets(root)?;
        for asset in &held {
            for own in asset.material.skin.iter().chain(&asset.material.shapes) {
                axiom_assets::resolve_file(root, Path::new(own))
                    .map_err(|error| Error(format!("{own}: {}", error.0)))?;
            }
        }
        let models = one.visual.materials.keys().map(String::as_str);
        let pictures = one.surfaces.materials.values();
        let pictures = pictures.flat_map(|material| material.dependencies());
        let clips = one.animators.clip_paths();
        let named = models.chain(pictures).chain(clips).chain(one.audio.clips());
        let files = named.map(|own| root.join(own)).chain([file.clone()]);
        let files = stamps(files);
        let mut checked = checked();
        checked.fine.insert(file, files);
        checked.held.extend(held);
        Ok(())
    }
}

/// A project ready to play and what the console should say about it.
#[derive(Debug, Clone)]
pub struct Playable {
    pub project: Project,
    pub warnings: Vec<String>,
    /// Those of the warnings that are of files that are missing or broken,
    /// also of prefabs: what needs them is left out. Nobody should ship that.
    pub broken: Vec<String>,
}

/// Ids of prefab instances start here.
pub const POOL_IDS: u32 = axiom_game::limits::STOCK_IDS;

/// How many instances of a prefab to prepare when its scripts do not say.
fn default_count(objects: usize) -> usize {
    match objects {
        0..=2 => 64,
        3..=8 => 32,
        // A wave comes in one tick; very large ones take room.
        _ => (3000 / objects).clamp(16, 32),
    }
}

/// Kinds of prefabs with a whole stock each. When scripts name more, as in a
/// table of weapons, all share what these would have: a level is not to wait
/// for hundreds of copies few of which are made. A kind that runs low gets
/// more while the game runs.
const FULL_STOCKS: usize = 8;

/// The stock of one of `kinds` prefabs nobody told the number of.
fn shared_count(objects: usize, kinds: usize) -> usize {
    let whole = default_count(objects);
    match kinds > FULL_STOCKS {
        true => (whole * FULL_STOCKS / kinds).max(2),
        false => whole,
    }
}

fn prefab_paths(value: &Value, out: &mut BTreeMap<String, usize>) {
    match value {
        Value::String(text) if text.ends_with(".aprefab") => {
            out.entry(text.clone()).or_default();
        }
        Value::Array(items) => items.iter().for_each(|item| prefab_paths(item, out)),
        Value::Object(map) => map.values().for_each(|item| prefab_paths(item, out)),
        _ => {}
    }
}

/// Prefabs a script names in quotes without the extension, as in
/// `ctx.instantiate("Prefabs/Bullet")`.
fn quoted_prefabs(root: &Path, source: &str, out: &mut BTreeMap<String, usize>) {
    for text in source.split('"') {
        if text.is_empty() || text.len() > 256 || text.contains(['\n', '\\', '`']) {
            continue;
        }
        let path = format!("{text}.aprefab");
        if !out.contains_key(&path) && axiom_assets::resolve_file(root, Path::new(&path)).is_ok() {
            out.insert(path, 0);
        }
    }
}

/// Prefabs the scripts name, with the counts they ask for.
struct Needs<'a> {
    root: &'a Path,
    /// What each script file (with its libraries) names.
    scripts: BTreeMap<String, BTreeMap<String, usize>>,
}

impl Needs<'_> {
    fn of_script(&mut self, path: &str) -> Result<&BTreeMap<String, usize>> {
        if !self.scripts.contains_key(path) {
            let source = Project::read_script(self.root, path)?;
            let mut found =
                script_prefabs(&source).map_err(|error| Error(format!("{path}: {error}")))?;
            quoted_prefabs(self.root, &source, &mut found);
            for (library, text) in Project::read_libraries(self.root, path, &source)? {
                let more =
                    script_prefabs(&text).map_err(|error| Error(format!("{library}: {error}")))?;
                quoted_prefabs(self.root, &text, &mut found);
                for (prefab, count) in more {
                    let slot = found.entry(prefab).or_default();
                    *slot = (*slot).max(count);
                }
            }
            self.scripts.insert(path.to_owned(), found);
        }
        Ok(&self.scripts[path])
    }

    fn of<'c>(
        &mut self,
        components: impl Iterator<Item = &'c ScriptComponent>,
    ) -> Result<BTreeMap<String, usize>> {
        let mut out = BTreeMap::new();
        for component in components {
            for (prefab, count) in self.of_script(&component.path)? {
                let slot: &mut usize = out.entry(prefab.clone()).or_default();
                *slot = (*slot).max(*count);
            }
            for value in component.fields.values() {
                prefab_paths(value, &mut out);
                if let Some(path) = value.as_str().filter(|path| path.ends_with(".adata")) {
                    let (_, _, values) = Project::data_values(self.root, path)?;
                    prefab_paths(&Value::Object(values), &mut out);
                }
            }
        }
        Ok(out)
    }
}

impl Project {
    /// The project with the prefabs its scripts create prepared as pools of
    /// inactive instances. Hosts (the editor's Play and built games) run
    /// this one.
    pub fn for_play(&self, root: &Path) -> Result<Playable> {
        self.made_ready(root, false)
    }

    /// [`Self::for_play`] with an instance of every prefab scripts name, all
    /// of them looked over: for a build and for checks, where nothing may
    /// come to light only later.
    pub fn for_build(&self, root: &Path) -> Result<Playable> {
        self.made_ready(root, true)
    }

    fn made_ready(&self, root: &Path, whole: bool) -> Result<Playable> {
        // Without fonts (a build with no window) they stay as they are.
        if self.ui.texts.values().any(|text| text.line_sized) {
            let new = self.clone().renewed(root);
            return new
                .with_material_files(root)
                .unwrap_or(new)
                .playable(root, whole);
        }
        match self.with_material_files(root) {
            Some(new) => new.playable(root, whole),
            None => self.playable(root, whole),
        }
    }

    fn playable(&self, root: &Path, whole: bool) -> Result<Playable> {
        let mut playable = match self.lacks_files(root) {
            // The game goes on without them, as it does without prefabs.
            true => {
                let lost = self.lost_files(root);
                let mut playable = self.without_lost(&lost)?.with_prefabs(root, whole)?;
                let told: Vec<String> = lost.into_iter().map(|own| own.error).collect();
                playable.warnings.splice(0..0, told.iter().cloned());
                playable.broken.splice(0..0, told);
                playable
            }
            false => self.with_prefabs(root, whole)?,
        };
        if let Some(fit) = playable.project.for_game() {
            playable.project = fit;
        }
        playable.warnings.extend(self.dark_suns());
        playable.warnings.extend(self.covered_controls());
        Ok(playable)
    }

    fn with_prefabs(&self, root: &Path, whole: bool) -> Result<Playable> {
        let (mut warnings, mut broken) = (Vec::new(), Vec::new());
        if self.scripts.is_empty() {
            return Ok(Playable {
                project: self.clone(),
                warnings,
                broken,
            });
        }
        let mut needs = Needs {
            root,
            scripts: BTreeMap::new(),
        };
        // Prefabs create prefabs: follow their scripts too.
        let mut wanted: BTreeMap<String, (Prefab, usize)> = BTreeMap::new();
        let mut found = needs.of(self.scripts.values().flatten())?;
        while !found.is_empty() {
            let mut next = BTreeMap::new();
            for (path, count) in std::mem::take(&mut found) {
                if let Some((_, known)) = wanted.get_mut(&path) {
                    *known = (*known).max(count);
                    continue;
                }
                // One that cannot be made is told of, the game goes on.
                let prefab = match Prefab::load(root, &path) {
                    Ok(prefab) => prefab,
                    Err(error) => {
                        warnings.push(format!("{path}: {error}"));
                        continue;
                    }
                };
                let objects = prefab.clip.objects.iter();
                let read = needs
                    .of(objects.flat_map(|object| &object.scripts))
                    .and_then(|inner| {
                        // The files of one that is built while the game runs
                        // are read then: a level is not to wait for them.
                        if whole || count > 0 {
                            checked::prefab(root, &path, &prefab)?;
                        }
                        Ok(inner)
                    });
                match read {
                    Ok(inner) => {
                        for (path, count) in inner {
                            let slot: &mut usize = next.entry(path).or_default();
                            *slot = (*slot).max(count);
                        }
                        wanted.insert(path, (prefab, count));
                    }
                    Err(error) => broken.push(format!("{path}: {error}")),
                }
            }
            found = next;
        }
        warnings.extend(broken.iter().cloned());
        if wanted.is_empty() {
            return Ok(Playable {
                project: self.clone(),
                warnings,
                broken,
            });
        }
        let kinds = wanted.values().filter(|(_, count)| *count == 0).count();
        // Only what somebody told the number of is there from the start.
        let mut stock = Vec::new();
        if !whole {
            for (path, (prefab, count)) in &wanted {
                if *count == 0 {
                    let objects = prefab.clip.objects.len();
                    stock.push((path.clone(), shared_count(objects, kinds)));
                }
            }
            wanted.retain(|_, (_, count)| *count > 0);
        }
        let mut counts: BTreeMap<&str, usize> = wanted
            .iter()
            .map(|(path, (_, count))| (path.as_str(), (*count).clamp(1, MAX_POOL)))
            .collect();
        let asked = counts.clone();
        // What does not fit the scene's limits is prepared in smaller
        // numbers.
        loop {
            let room = MAX_NODES.saturating_sub(self.scene.nodes.len());
            let total: usize = counts
                .iter()
                .map(|(path, count)| count * wanted[*path].0.clip.objects.len())
                .sum();
            let built = if total > room {
                Err(Error(format!("a scene holds at most {MAX_NODES} objects")))
            } else {
                self.with_pools(&wanted, &counts)
            };
            match built {
                Ok(mut project) => {
                    project.stock = std::mem::take(&mut stock);
                    for (path, count) in &counts {
                        if *count < asked[path] {
                            warnings.push(format!(
                                "{path}: {count} instances are prepared instead of {}",
                                asked[path]
                            ));
                        }
                    }
                    return Ok(Playable {
                        project,
                        warnings,
                        broken,
                    });
                }
                Err(error) => {
                    if counts.values().all(|count| *count == 1) {
                        return Err(Error(format!("prefabs for instantiate: {error}")));
                    }
                    counts
                        .values_mut()
                        .for_each(|count| *count = (*count).div_ceil(2));
                }
            }
        }
    }

    fn with_pools(
        &self,
        wanted: &BTreeMap<String, (Prefab, usize)>,
        counts: &BTreeMap<&str, usize>,
    ) -> Result<Project> {
        let mut project = self.clone();
        // Ids the scene does not reach: they stay the same while the scene
        // is edited during Play.
        project.high_id = project.high_id.max(POOL_IDS);
        for (path, (prefab, _)) in wanted {
            let mut roots = Vec::new();
            for _ in 0..counts[path.as_str()] {
                let pasted = project
                    .paste_objects(&prefab.clip, PasteTarget::Under(None))
                    .map_err(|error| Error(format!("{path}: {error}")))?;
                let root = *pasted
                    .first()
                    .ok_or_else(|| Error(format!("{path}: empty prefab")))?;
                project.prefabs.insert(root, path.clone());
                roots.push(root);
            }
            project.pools.push(Pool {
                path: path.clone(),
                roots,
            });
        }
        project.settle_extras();
        project.validated_scene()?;
        Ok(project)
    }

    /// Objects out of the game at the start, with their children: switched
    /// off, or prefab instances waiting to be created.
    pub fn inactive_objects(&self) -> BTreeSet<u32> {
        self.with_children(
            self.inactive
                .iter()
                .copied()
                .chain(
                    self.pools
                        .iter()
                        .flat_map(|pool| pool.roots.iter().copied()),
                )
                .collect(),
        )
    }

    /// Every object of the prefab pools.
    pub fn pooled_objects(&self) -> BTreeSet<u32> {
        self.with_children(
            self.pools
                .iter()
                .flat_map(|pool| pool.roots.iter().copied())
                .collect(),
        )
    }

    fn with_children(&self, mut out: BTreeSet<u32>) -> BTreeSet<u32> {
        if out.is_empty() {
            return out;
        }
        loop {
            let before = out.len();
            for node in &self.scene.nodes {
                if node.parent.is_some_and(|parent| out.contains(&parent)) {
                    out.insert(node.id);
                }
            }
            if out.len() == before {
                return out;
            }
        }
    }

    /// What scripts may change on lights, cameras and Audio Sources.
    pub fn looks(&self) -> BTreeMap<u32, Look> {
        let mut looks: BTreeMap<u32, Look> = BTreeMap::new();
        for (&id, light) in &self.lights.components {
            looks.entry(id).or_default().light = Some(LightLook {
                on: true,
                color: light.color,
                intensity: light.intensity,
                range: light.range,
                spot_angle: light.spot_angle,
            });
        }
        for (&id, camera) in &self.cameras.components {
            looks.entry(id).or_default().camera = Some(CameraLook {
                fov: camera.fov_degrees,
                front_fov: camera.front_fov_degrees,
                near: camera.near,
                far: camera.far,
                orthographic: camera.orthographic,
                background: (camera.clear != crate::CameraClear::Skybox)
                    .then_some(camera.background),
            });
        }
        for id in self.meshes.fronts() {
            looks.entry(id).or_default().front = true;
        }
        for (&id, audio) in &self.audio.components {
            looks.entry(id).or_default().audio = Some(AudioLook {
                volume: audio.volume,
                pitch: audio.pitch,
                group: audio.group.as_str().into(),
                clip: None,
            });
        }
        looks
    }

    /// Switch an object on or off at the start (Unity's checkbox by the
    /// object's name).
    pub fn stage_active(&self, id: u32, active: bool) -> Result<Project> {
        let mut candidate = self.clone();
        if active {
            candidate.inactive.remove(&id);
        } else {
            candidate.inactive.insert(id);
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    /// Give an object a tag, or take it away (empty).
    pub fn stage_tag(&self, id: u32, tag: &str) -> Result<Project> {
        let tag = tag.trim();
        let mut candidate = self.clone();
        if tag.is_empty() {
            candidate.tags.remove(&id);
        } else {
            candidate.tags.insert(id, tag.to_owned());
        }
        candidate.validated_scene()?;
        Ok(candidate)
    }

    pub(crate) fn validate_switches(&self) -> Result<()> {
        if self.inactive.is_empty() && self.tags.is_empty() {
            return Ok(());
        }
        let known: BTreeSet<u32> = self.scene.nodes.iter().map(|node| node.id).collect();
        if !self.inactive.is_subset(&known) {
            return Err(Error("an unknown object is switched off".into()));
        }
        for (id, tag) in &self.tags {
            if !known.contains(id) || tag.trim().is_empty() || tag.chars().count() > 64 {
                return Err(Error("a tag has 1…64 characters and an object".into()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Node, Scene, Transform};
    use serde_json::json;

    /// Builds with fonts and without them play scenes with texts of old files.
    #[test]
    fn texts_of_old_files_are_played() {
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node(1, "A", None)],
        });
        let root = Path::new(".");
        let mut project = Project::from_scene(root, &scene.unwrap(), None, None).unwrap();
        project.empty_nodes.insert(1);
        project.ui.canvases.insert(1, Default::default());
        let text = axiom_game::ui_widgets::TextSettings {
            line_sized: true,
            ..Default::default()
        };
        project.ui.texts.insert(1, text);
        assert!(project.for_play(root).is_ok());
    }

    fn node(id: u32, name: &str, parent: Option<u32>) -> Node {
        Node {
            id,
            name: name.into(),
            parent,
            transform: Transform::default(),
            asset: None,
        }
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("axiom-play-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Scripts")).unwrap();
        folder
    }

    /// A gun, and prefabs: a bullet with a lamp whose script makes sparks.
    fn arsenal(root: &Path) -> Project {
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        write(
            "Scripts/Gun.rhai",
            "fn fields() { #{ bullet: asset(\"prefab\") } }
             fn update(ctx) {
                 if ctx.frame == 2 { ctx.state.shot = ctx.instantiate(ctx.fields.bullet, vec3(0, 5, 0)); }
             }",
        );
        write(
            "Scripts/Bullet.rhai",
            "fn fields() { #{ lamp: object() } }
             fn prefabs() { #{ \"Spark\": 100 } }
             fn start(ctx) {
                 ctx.fields.lamp.light_intensity = 3.0;
                 ctx.instantiate(\"Spark\", ctx.position);
             }",
        );
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![
                node(1, "Gun", None),
                node(2, "Bullet", None),
                node(3, "Lamp", Some(2)),
                node(4, "Spark", None),
            ],
        })
        .unwrap();
        let mut project = Project::from_scene(root, &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2, 3, 4]);
        project
            .lights
            .components
            .insert(3, crate::LightSettings::new(crate::LightKind::Point));
        let mut bullet = ScriptComponent::new("Scripts/Bullet.rhai");
        bullet.fields.insert("lamp".into(), json!({"id": 3}));
        project.scripts.insert(2, vec![bullet]);
        project.tags.insert(2, "ammo".into());
        for (id, path) in [(2, "Bullet.aprefab"), (4, "Spark.aprefab")] {
            project.export_prefab(id).unwrap().save(root, path).unwrap();
            project = project.stage_delete(id).unwrap().0;
        }
        let mut gun = ScriptComponent::new("Scripts/Gun.rhai");
        gun.fields.insert("bullet".into(), json!("Bullet.aprefab"));
        project.scripts.insert(1, vec![gun]);
        project.validated_scene().unwrap();
        project
    }

    /// Many kinds of prefabs named in a table share what a few would have; a
    /// number somebody wrote is kept.
    #[test]
    fn many_kinds_of_prefabs_share_their_stock() {
        let root = folder("table");
        let project = arsenal(&root);
        let spark = Prefab::load(&root, "Spark.aprefab").unwrap();
        let play = |kinds: usize| {
            let names: Vec<String> = (0..kinds).map(|at| format!("\"W{at}.aprefab\"")).collect();
            for at in 0..kinds {
                spark.save(&root, &format!("W{at}.aprefab")).unwrap();
            }
            let table = format!(
                "fn prefabs() {{ #{{ \"Spark\": 100 }} }} fn arms() {{ [{}] }}",
                names.join(", ")
            );
            std::fs::write(root.join("Scripts/Gun.rhai"), table).unwrap();
            let playable = project.for_play(&root).unwrap();
            assert!(playable.warnings.is_empty(), "{:?}", playable.warnings);
            // Only the one with a number is there before the start.
            let play = &playable.project;
            assert_eq!(play.pools.len(), 1);
            assert_eq!(play.pools[0].roots.len(), 100);
            let stock = &play.stock;
            let own = stock.iter().find(|(path, _)| path == "W0.aprefab");
            // A build has and looks over one of each.
            let whole = project.for_build(&root).unwrap().project;
            assert!(whole.stock.is_empty());
            assert_eq!(whole.pools.len(), stock.len() + 1);
            (own.unwrap().1, stock.len())
        };
        assert_eq!(play(3), (64, 4));
        let (each, all) = play(43);
        assert_eq!(all, 44);
        assert!((2..=12).contains(&each), "{each}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// What a material file says goes before the copies in prefabs and
    /// scenes; those are for when it is gone.
    #[test]
    fn material_files_go_before_copies_of_them() {
        use axiom_assets::surfaces::{MaterialFile, SurfaceMaterial};
        let root = folder("copies");
        let mut project = arsenal(&root);
        let of = |red: f32| SurfaceMaterial {
            tint: [red, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        MaterialFile::save(&root, "Glow.amat", &of(1.0)).unwrap();
        let mut prefab = Prefab::load(&root, "Bullet.aprefab").unwrap();
        let cube = axiom_assets::builtin::Primitive::Cube.path();
        let object = &mut prefab.clip.objects[0];
        (object.asset, object.empty) = (Some(cube.into()), false);
        object.material = Some("Glow.amat".into());
        prefab.clip.materials.insert("Glow.amat".into(), of(1.0));
        prefab.save(&root, "Bullet.aprefab").unwrap();
        let stamp = prefab.stamp();
        // The scene has a copy as well.
        let materials = &mut project.surfaces.materials;
        materials.insert("Glow.amat".into(), of(1.0));
        let played = |project: &Project| {
            let play = project.for_build(&root).unwrap().project;
            play.surfaces.materials["Glow.amat"].tint[0]
        };
        assert_eq!(played(&project), 1.0);
        MaterialFile::save(&root, "Glow.amat", &of(0.25)).unwrap();
        assert_eq!(played(&project), 0.25);
        project.surfaces.materials.clear();
        assert_eq!(played(&project), 0.25);
        let read = Prefab::load(&root, "Bullet.aprefab").unwrap();
        assert_eq!(read.stamp(), stamp, "it is no change of the prefab");
        std::fs::remove_file(root.join("Glow.amat")).unwrap();
        assert_eq!(played(&project), 1.0);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A character with a collider larger than its capsule and a Rigidbody
    /// walks as without them, takes them along, and stops others with them;
    /// placed in the scene and made by a script.
    #[test]
    fn characters_walk_with_their_own_colliders() {
        let root = folder("walker");
        std::fs::write(
            root.join("Scripts/Walk.rhai"),
            "fn update(ctx) { ctx.simple_move = [2, 0, 0]; }",
        )
        .unwrap();
        std::fs::write(
            root.join("Scripts/Make.rhai"),
            r#"fn update(ctx) { if ctx.frame == 1 { ctx.instantiate("Walker", vec3(0, 1, 20)); } }"#,
        )
        .unwrap();
        let nodes = vec![node(1, "Ground", None), node(2, "Walker", None)];
        let scene = Scene::new(Document { version: 1, nodes }).unwrap();
        let mut project = Project::from_scene(&root, &scene, None, None).unwrap();
        project.empty_nodes.extend([1, 2]);
        project.scene.nodes[1].transform.translation = [0.0, 1.0, 0.0];
        let body = |node: u32, half: [f32; 3], dynamic: bool| -> axiom_game::BodySpec {
            serde_json::from_value(json!({"node": node, "half_extents": half, "dynamic": dynamic}))
                .unwrap()
        };
        let bodies = vec![
            body(1, [50.0, 0.01, 50.0], false),
            body(2, [0.8, 1.2, 0.8], true),
        ];
        project.rules = Some(axiom_game::Rules::physics_only(bodies));
        let walkers = &mut project.physics.character_controllers;
        walkers.insert(2, Default::default());
        project
            .scripts
            .insert(2, vec![ScriptComponent::new("Scripts/Walk.rhai")]);
        let prefab = project.export_prefab(2).unwrap();
        prefab.save(&root, "Walker.aprefab").unwrap();
        project
            .scripts
            .insert(1, vec![ScriptComponent::new("Scripts/Make.rhai")]);
        let play = project.for_play(&root).unwrap().project;
        let mut game = play.start_portable_game(&root).unwrap();
        for _ in 0..120 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        let game = game.game();
        let at = game.node_world(2).unwrap().w_axis.truncate();
        assert!((at.x - 4.0).abs() < 0.2 && (at.y - 1.0).abs() < 0.2, "{at}");
        // Its box is where it is, wider than the capsule.
        let hit = |z: f32| {
            let ray = axiom_physics::queries::Ray {
                origin: [at.x + 5.0, 1.0, z + 0.7],
                direction: [-1.0, 0.0, 0.0],
                distance: 10.0,
                filter: Default::default(),
            };
            let hit = axiom_physics::queries::raycast(game.world(), ray).unwrap();
            hit.map(|hit| at.x + 5.0 - hit.distance as f32)
        };
        for z in [0.0, 20.0] {
            let face = hit(z).unwrap();
            assert!((face - at.x - 0.8).abs() < 0.1, "{z}: {face} by {at}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prefabs_of_scripts_wait_and_come_alive() {
        let root = folder("pools");
        let project = arsenal(&root);
        let playable = project.for_play(&root).unwrap();
        assert!(playable.warnings.is_empty(), "{:?}", playable.warnings);
        let play = &playable.project;
        let sizes: Vec<_> = play
            .pools
            .iter()
            .map(|pool| (pool.path.as_str(), pool.roots.len()))
            .collect();
        assert_eq!(sizes, [("Spark.aprefab", 100)]);
        assert_eq!(play.stock, [("Bullet.aprefab".to_owned(), 64)]);
        assert_eq!(play.pooled_objects().len(), 100);
        assert_eq!(play.inactive_objects(), play.pooled_objects());
        // Pools are never saved.
        assert!(!serde_json::to_string(play).unwrap().contains("pools"));
        // A build has one of each from the start.
        let whole = project.for_build(&root).unwrap();
        let play = &whole.project;
        let mut game = play.start_portable_game(&root).unwrap();
        let count = |game: &axiom_game::Game| {
            play.scene
                .nodes
                .iter()
                .filter(|node| game.is_active(node.id))
                .count()
        };
        assert_eq!(count(game.game()), 1);
        for _ in 0..4 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        assert_eq!(count(game.game()), 4, "gun, bullet, lamp and spark");
        // The bullet's field names its own copy of the lamp.
        let lit: Vec<f32> = play
            .lights
            .components
            .keys()
            .filter(|id| game.game().is_active(**id))
            .map(|id| game.game().look(*id).unwrap().light.unwrap().intensity)
            .collect();
        assert_eq!(lit, [3.0]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn missing_prefabs_warn_and_huge_pools_shrink() {
        let root = folder("limits");
        let mut project = arsenal(&root);
        std::fs::write(
            root.join("Scripts/Many.rhai"),
            "fn prefabs() { #{ \"Bullet\": 2000, \"Spark\": 2000, \"Lost\": 1 } }",
        )
        .unwrap();
        project
            .scripts
            .insert(1, vec![ScriptComponent::new("Scripts/Many.rhai")]);
        // Each audio source counts against its own limit.
        let playable = project.for_play(&root).unwrap();
        assert!(playable.warnings.iter().any(|text| text.contains("Lost")));
        for pool in &playable.project.pools {
            assert!(pool.roots.len() >= 1000, "{}", pool.roots.len());
        }
        // A name in quotes is enough, with or without the extension.
        std::fs::write(
            root.join("Scripts/Many.rhai"),
            "fn update(ctx) { ctx.state.id = ctx.instantiate(\"Spark\"); }",
        )
        .unwrap();
        let named = project.for_play(&root).unwrap();
        assert!(named.project.pools.is_empty());
        assert_eq!(named.project.stock[0].0, "Spark.aprefab");
        let mut game = named.project.start_portable_game(&root).unwrap();
        game.advance(axiom_game::FIXED_DT).unwrap();
        assert!(game.game().stage_size() > named.project.scene.nodes.len());
        // A scene without scripts plays as it is.
        project.scripts.clear();
        let plain = project.for_play(&root).unwrap();
        assert!(plain.project.pools.is_empty() && plain.warnings.is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn switched_off_objects_and_tags_are_checked_copied_and_saved() {
        let root = folder("switches");
        let project = arsenal(&root);
        let project = project.stage_active(1, false).unwrap();
        let project = project.stage_tag(1, " weapon ").unwrap();
        assert!(project.stage_active(99, false).is_err());
        assert!(project.stage_tag(1, &"x".repeat(65)).is_err());
        let text = serde_json::to_string(&project).unwrap();
        let loaded: Project = serde_json::from_str(&text).unwrap();
        assert_eq!(loaded.tags, project.tags);
        assert_eq!(loaded.inactive, project.inactive);
        let clip = project.export_objects(&[1]).unwrap();
        let (copied, roots) = project
            .stage_paste(&clip, PasteTarget::Under(None))
            .unwrap();
        assert!(copied.inactive.contains(&roots[0]));
        assert_eq!(copied.tags[&roots[0]], "weapon");
        let (deleted, _) = copied.stage_delete(roots[0]).unwrap();
        assert!(!deleted.inactive.contains(&roots[0]));
        let mut game = project.start_portable_game(&root).unwrap();
        game.advance(axiom_game::FIXED_DT).unwrap();
        assert!(!game.game().is_active(1));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
