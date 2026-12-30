//! Prefabs opened, changed and saved beside a scene.
use super::*;
use crate::authoring::prefabs;
use axiom_project::{LightKind, LightSettings, ScriptComponent};
use serde_json::json;

struct Bench {
    root: PathBuf,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const PATH: &str = "Prefabs/Soldier.aprefab";

impl Bench {
    /// A folder with a scene that has two soldiers of a prefab, the second
    /// with a longer lamp and at another place.
    fn new(name: &str) -> (Self, ProjectSession, [u32; 2]) {
        let root = std::env::temp_dir().join(format!("axiom-mode-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Mind.rhai"), "fn fields() { #{ speed: 1.0 } }").unwrap();
        let bench = Self { root };
        let mut session = ProjectSession::new(&bench.root).unwrap();
        let body = session.add_cube().unwrap();
        session.rename(body, "Soldier");
        let lamp = session.add_cube().unwrap();
        session.rename(lamp, "Lamp");
        let (generation, revision) = (session.document_generation(), session.revision());
        session
            .reparent_object(lamp, Some(body), generation, revision)
            .unwrap();
        session.change(|project| {
            let cube = axiom_assets::builtin::Primitive::Cube.path();
            let mut nodes = project.scene.nodes.iter_mut();
            nodes.find(|node| node.id == body).unwrap().asset = Some(cube.into());
            let meshes = &mut project.visual.materials;
            meshes.entry(cube.into()).or_default();
            project
                .lights
                .components
                .insert(lamp, LightSettings::new(LightKind::Point));
            let mind = ScriptComponent::new("Mind.rhai");
            project.scripts.insert(body, vec![mind]);
        });
        assert_eq!(prefabs::create(&mut session, body, None).unwrap(), PATH);
        let other = prefabs::instantiate(&mut session, PATH, None, Some([9.0, 0.0, 0.0])).unwrap();
        session.change(|project| {
            let lamp = lamp_of(project, other);
            project.lights.components.get_mut(&lamp).unwrap().range = 77.0;
        });
        session.save_new(&bench.root.join("Main.ascene")).unwrap();
        (bench, session, [body, other])
    }

    fn file(&self) -> axiom_project::Prefab {
        axiom_project::Prefab::load(&self.root, PATH).unwrap()
    }
}

impl ProjectSession {
    fn change(&mut self, edit: impl FnOnce(&mut Project)) {
        let mut candidate = self.project().clone();
        edit(&mut candidate);
        self.commit_prefab(candidate, true).unwrap();
    }

    fn rename(&mut self, id: u32, name: &str) {
        self.change(|project| {
            let mut nodes = project.scene.nodes.iter_mut();
            nodes.find(|node| node.id == id).unwrap().name = name.into();
        });
    }
}

fn lamp_of(project: &Project, soldier: u32) -> u32 {
    let mut nodes = project.scene.nodes.iter();
    let lamp = nodes.find(|node| node.parent == Some(soldier) && node.name == "Lamp");
    lamp.unwrap().id
}

fn light(project: &Project, soldier: u32) -> (f32, f32) {
    let light = &project.lights.components[&lamp_of(project, soldier)];
    (light.intensity, light.range)
}

fn text(project: &Project) -> String {
    serde_json::to_string(project).unwrap()
}

fn brighten(session: &mut ProjectSession, intensity: f32) {
    let root = session.prefab_state().unwrap().root;
    session.change(|project| {
        let lamp = lamp_of(project, root);
        project.lights.components.get_mut(&lamp).unwrap().intensity = intensity;
    });
}

#[test]
fn a_prefab_is_opened_changed_and_saved_beside_the_scene() {
    let (bench, mut session, [one, two]) = Bench::new("save");
    // Work in the scene that is not saved, and a selection.
    session.rename(two, "Ivan");
    session.select(Some(two)).unwrap();
    let (scene, revision) = (session.project().clone(), session.revision());
    let undo = session.history.undo.len();
    let old = light(&scene, one).1;
    session.open_prefab(PATH).unwrap();
    let open = session.prefab_state().unwrap();
    assert_eq!((open.name.as_str(), open.dirty), ("Soldier", false));
    let names: Vec<&str> = session
        .project()
        .objects()
        .map(|node| node.name.as_str())
        .collect();
    assert_eq!(names, ["Soldier", "Lamp"]);
    assert!(!session.can_undo() && session.path().is_none());
    assert_eq!(session.selected(), Some(open.root));
    // Everything goes under the root, which stays.
    let cube = session.add_cube().unwrap();
    let parent = session.project().parents()[&cube];
    assert_eq!(parent, open.root);
    session.undo().unwrap();
    let impact = session.prepare_delete(DeleteRequest {
        ids: vec![open.root],
        generation: session.document_generation(),
    });
    assert!(impact.map_or(true, |deletion| session.commit_delete(deletion).is_err()));
    brighten(&mut session, 50.0);
    assert!(session.prefab_state().unwrap().dirty && session.is_dirty());
    // The file and the scene have it only once it is saved.
    assert_eq!(bench.file().clip.objects[1].light.unwrap().intensity, 8.0);
    assert_eq!(
        session.with_scene(|scene| scene.project().scene.clone()),
        scene.scene
    );
    session.save().unwrap();
    assert!(!session.prefab_state().unwrap().dirty);
    assert_eq!(bench.file().clip.objects[1].light.unwrap().intensity, 50.0);
    // Its own history: back to what is in the scene it does not reach.
    assert!(session.undo().unwrap() && session.redo().unwrap());
    session.close_prefab(false).unwrap();
    assert!(session.prefab_state().is_none());
    assert_eq!(session.selected(), Some(two));
    assert_eq!(session.history.undo.len(), undo);
    assert!(session.is_dirty() && session.revision() != revision);
    let now = session.project();
    assert_eq!(light(now, one), (50.0, old));
    assert_eq!(light(now, two), (50.0, 77.0), "its own range stays");
    let node = now.scene.nodes.iter().find(|node| node.id == two).unwrap();
    assert_eq!(node.name, "Ivan");
    assert_eq!(node.transform.translation[0], 9.0);
    // Undo in the scene takes back the name, not the prefab.
    session.undo().unwrap();
    let node = |session: &ProjectSession| {
        let mut nodes = session.project().scene.nodes.iter();
        nodes.find(|node| node.id == two).unwrap().name.clone()
    };
    assert_eq!(node(&session), "Soldier");
    assert_eq!(light(session.project(), one), (50.0, old));
    assert_eq!(light(session.project(), two), (50.0, 77.0));
    session.redo().unwrap();
    assert_eq!(node(&session), "Ivan");
    assert_eq!(light(session.project(), two), (50.0, 77.0));
}

#[test]
fn a_prefab_closed_without_saving_leaves_no_trace() {
    let (bench, mut session, _) = Bench::new("drop");
    let bytes = std::fs::read(bench.root.join(PATH)).unwrap();
    let (project, revision) = (session.project().clone(), session.revision());
    session.open_prefab(PATH).unwrap();
    brighten(&mut session, 50.0);
    session.undo().unwrap();
    session.redo().unwrap();
    // The window has to ask.
    assert!(session.request_prefab(PrefabRequest::Close).unwrap());
    session.answer_prefab(None).unwrap();
    assert!(session.prefab_state().is_some());
    assert!(session.request_prefab(PrefabRequest::Close).unwrap());
    session.answer_prefab(Some(false)).unwrap();
    assert!(session.prefab_state().is_none());
    assert_eq!(std::fs::read(bench.root.join(PATH)).unwrap(), bytes);
    assert_eq!(session.revision(), revision);
    assert!(!session.is_dirty() && text(session.project()) == text(&project));
}

/// Another scene, closed while its prefab is edited, is right when it is
/// opened, and its own changes are still there.
#[test]
fn closed_scenes_follow_when_they_are_opened() {
    let (bench, mut session, [one, two]) = Bench::new("closed");
    let main = session.path().unwrap().to_path_buf();
    let root = bench.root.clone();
    session.open_empty(&root).unwrap();
    session.open_prefab(PATH).unwrap();
    brighten(&mut session, 33.0);
    session.close_prefab(true).unwrap();
    session.open(&main, &root).unwrap();
    assert_eq!(light(session.project(), one).0, 33.0);
    assert_eq!(light(session.project(), two), (33.0, 77.0));
    let info = prefabs::info(&session, two);
    assert_eq!(info["instance"]["count"], 1, "{info}");
    let token = info["instance"]["overrides"][0]["token"].as_str().unwrap();
    // Given to the file, all have it; taken back, it is as the others.
    prefabs::apply_override(&mut session, two, token).unwrap();
    assert_eq!(light(session.project(), one), (33.0, 77.0));
    assert_eq!(bench.file().clip.objects[1].light.unwrap().range, 77.0);
    session.change(|project| {
        let lamp = lamp_of(project, two);
        project.lights.components.get_mut(&lamp).unwrap().intensity = 1.0;
    });
    let info = prefabs::info(&session, two);
    let token = info["instance"]["overrides"][0]["token"].as_str().unwrap();
    prefabs::revert_override(&mut session, two, token).unwrap();
    assert_eq!(light(session.project(), two), (33.0, 77.0));
}

/// A scene that only the game goes to has the prefab as it is now, in the
/// editor and in a build, which has no file of it.
#[test]
fn games_and_builds_have_prefabs_as_they_are() {
    let (bench, mut session, [one, two]) = Bench::new("build");
    let root = bench.root.clone();
    session.open_empty(&root).unwrap();
    session.open_prefab(PATH).unwrap();
    brighten(&mut session, 33.0);
    session.close_prefab(true).unwrap();
    let scene = Project::load_named_scene(&root, "Main").unwrap();
    assert_eq!(light(&scene, one).0, 33.0);
    assert_eq!(light(&scene, two), (33.0, 77.0));
    std::fs::write(
        root.join("Go.rhai"),
        "fn start(ctx) { ctx.load_scene(\"Main\"); }",
    )
    .unwrap();
    let cube = session.add_cube().unwrap();
    session.change(|project| {
        let go = ScriptComponent::new("Go.rhai");
        project.scripts.insert(cube, vec![go]);
    });
    let out = root.join("out");
    std::fs::create_dir(&out).unwrap();
    crate::system_builder::stage(session.project(), &root, &out).unwrap();
    assert!(!out.join("assets").join(PATH).exists());
    let scene = Project::load_named_scene(&out.join("assets"), "Main").unwrap();
    assert_eq!(light(&scene, two), (33.0, 77.0));
}

#[test]
fn a_prefab_with_lost_files_opens_and_loses_nothing() {
    let (bench, mut session, _) = Bench::new("lost");
    session.open_prefab(PATH).unwrap();
    let root = session.prefab_state().unwrap().root;
    session.change(|project| {
        let lamp = lamp_of(project, root);
        let nodes = &mut project.scene.nodes;
        let node = nodes.iter_mut().find(|node| node.id == lamp).unwrap();
        node.asset = Some("Models/gone.json".into());
        project
            .visual
            .materials
            .insert("Models/gone.json".into(), Default::default());
        project.scripts.get_mut(&root).unwrap()[0]
            .fields
            .insert("speed".into(), json!(4.5));
    });
    session.close_prefab(true).unwrap();
    std::fs::remove_file(bench.root.join("Mind.rhai")).unwrap();
    let before = bench.file();
    session.clear_console();
    session.open_prefab(PATH).unwrap();
    let told: Vec<String> = session.console().map(|line| line.text.clone()).collect();
    for name in ["Mind.rhai", "gone.json"] {
        assert!(
            told.iter().any(|text| text.contains(name)),
            "{name}: {told:?}"
        );
    }
    brighten(&mut session, 12.0);
    session.save().unwrap();
    let after = bench.file();
    assert_eq!(
        after.clip.objects[0].scripts,
        before.clip.objects[0].scripts
    );
    assert_eq!(
        after.clip.objects[1].asset.as_deref(),
        Some("Models/gone.json")
    );
    // A file that is no prefab does not open, and the scene stays.
    session.close_prefab(false).unwrap();
    std::fs::write(bench.root.join("Bad.aprefab"), "{").unwrap();
    assert!(session.open_prefab("Bad.aprefab").is_err());
    assert!(session.open_prefab("None.aprefab").is_err());
    assert!(session.prefab_state().is_none() && session.path().is_some());
}

#[test]
fn a_file_somebody_else_wrote_is_a_question() {
    let (bench, mut session, [one, _]) = Bench::new("outside");
    let write = |intensity: f32| {
        let mut file = bench.file();
        file.clip.objects[1].light.as_mut().unwrap().intensity = intensity;
        // The time of the file may be the same: another size.
        file.clip.objects[0].name.push('!');
        file.save(&bench.root, PATH).unwrap();
    };
    let wait = || std::thread::sleep(std::time::Duration::from_millis(520));
    session.open_prefab(PATH).unwrap();
    brighten(&mut session, 20.0);
    write(21.0);
    assert!(session.save().is_err(), "nothing is written over");
    assert!(session.prefab_state().unwrap().changed_outside);
    session.settle_prefab_file(Keep::Mine).unwrap();
    session.save().unwrap();
    assert_eq!(bench.file().clip.objects[1].light.unwrap().intensity, 20.0);
    write(22.0);
    wait();
    session.tend_prefab();
    assert!(session.prefab_state().unwrap().changed_outside);
    session.settle_prefab_file(Keep::File).unwrap();
    let open = session.prefab_state().unwrap();
    assert!(!open.dirty && !open.changed_outside);
    assert_eq!(light(session.project(), open.root).0, 22.0);
    session.with_scene(|scene| assert_eq!(light(scene.project(), one).0, 22.0));
    // Saved at once from now on.
    session.set_prefab_auto_save(true).unwrap();
    brighten(&mut session, 30.0);
    session.tend_prefab();
    assert_eq!(bench.file().clip.objects[1].light.unwrap().intensity, 30.0);
    session.close_prefab(false).unwrap();
    assert_eq!(light(session.project(), one).0, 30.0);
}

/// The game goes on while a prefab is edited; what was saved is still there
/// when it ends.
#[test]
fn a_prefab_is_edited_while_the_game_runs() {
    let (_bench, mut session, [one, two]) = Bench::new("play");
    session.prepare_play().unwrap();
    session.begin_play();
    session.open_prefab(PATH).unwrap();
    assert!(!session.is_playing() && session.game_runs());
    assert!(session.prefab_state().unwrap().playing);
    brighten(&mut session, 40.0);
    session.save().unwrap();
    let mut lines = session.console();
    assert!(lines.any(|line| line.source == "play" && line.level == LogLevel::Warning));
    drop(lines);
    session.with_scene(|scene| {
        assert!(scene.is_playing());
        scene.end_play().unwrap();
        assert_eq!(light(scene.project(), one).0, 40.0);
        assert!(!scene.is_playing());
    });
    session.close_prefab(false).unwrap();
    assert_eq!(light(session.project(), two), (40.0, 77.0));
    assert!(!session.is_dirty());
}

/// An element of an interface lies on a canvas while it is edited; the file
/// has none of that, and sizes and texts are as they were.
#[test]
fn a_prefab_of_an_interface_keeps_its_sizes() {
    let (bench, mut session, _) = Bench::new("ui");
    let button = session
        .add_object(
            AddRequest {
                parent: None,
                generation: session.document_generation(),
            },
            ObjectType::Interface(crate::interface_objects::Element::Button),
        )
        .unwrap();
    // The canvas came along and is not what is meant here.
    let buttons = &session.project().ui.buttons;
    let button = *buttons.keys().next().unwrap_or(&button);
    let path = prefabs::create(&mut session, button, None).unwrap();
    let before = axiom_project::Prefab::load(&bench.root, &path).unwrap();
    session.open_prefab(&path).unwrap();
    let project = session.project();
    let root = session.prefab_state().unwrap().root;
    let canvas = project.parents()[&root];
    assert!(project.ui.canvases.contains_key(&canvas));
    assert!(project.objects().all(|node| node.id != canvas));
    let listed = crate::project_commands::nodes(&session);
    assert!(listed["nodes"][0]["parent"].is_null(), "{listed}");
    let layout = project.ui_layout_in(&bench.root, [800.0, 600.0]);
    let wanted = before.clip.objects[0].ui.as_ref().unwrap().rect_transforms[&0].size_delta;
    assert_eq!(layout.rects[&root].size, wanted);
    // Saved without a change it is the same.
    session.settle_prefab_file(Keep::Mine).unwrap();
    session.save().unwrap();
    let after = axiom_project::Prefab::load(&bench.root, &path).unwrap();
    let plain = |prefab: &axiom_project::Prefab| {
        let mut objects = prefab.clip.objects.clone();
        objects.iter_mut().for_each(|own| own.world = None);
        serde_json::to_value(objects).unwrap()
    };
    assert_eq!(plain(&after), plain(&before));
    session.close_prefab(false).unwrap();
}

/// Files that move while a prefab is open are followed by both documents.
#[test]
fn files_move_under_an_open_prefab() {
    use crate::authoring::files;
    let (_bench, mut session, [one, _]) = Bench::new("move");
    session.open_prefab(PATH).unwrap();
    files::rename(&mut session, "Mind.rhai", "Brain.rhai").unwrap();
    let root = session.prefab_state().unwrap().root;
    assert_eq!(session.project().scripts[&root][0].path, "Brain.rhai");
    assert!(files::prepare_delete(&session, "Brain.rhai").is_err());
    assert!(files::prepare_delete(&session, PATH).is_err());
    files::rename(&mut session, "Prefabs", "Things").unwrap();
    assert_eq!(
        session.prefab_state().unwrap().path,
        "Things/Soldier.aprefab"
    );
    session.save().unwrap();
    session.close_prefab(false).unwrap();
    assert_eq!(session.project().scripts[&one][0].path, "Brain.rhai");
    assert_eq!(session.project().prefabs[&one], "Things/Soldier.aprefab");
}

/// A material changed in the prefab is changed in the scene, and undoing
/// something else there does not bring the old one back into its file.
#[test]
fn materials_are_shared_by_both_documents() {
    use axiom_assets::surfaces::{MaterialFile, SurfaceMaterial};
    let (bench, mut session, [one, _]) = Bench::new("material");
    let material = session.create_material_file("", "Steel").unwrap();
    session
        .assign_material(one, Some(material.clone()))
        .unwrap();
    prefabs::apply(&mut session, one).unwrap();
    session.rename(one, "Pjotr");
    session.open_prefab(PATH).unwrap();
    let red = SurfaceMaterial {
        tint: [1.0, 0.0, 0.0, 1.0],
        ..Default::default()
    };
    session.edit_material(&material, red.clone()).unwrap();
    session.close_prefab(true).unwrap();
    assert_eq!(session.project().surfaces.materials[&material], red);
    session.undo().unwrap();
    assert_eq!(session.project().surfaces.materials[&material], red);
    assert_eq!(MaterialFile::load(&bench.root, &material).unwrap(), red);
}

/// The material of a prefab only scripts make: the scene does not have it.
/// Edited while the game runs, the game shows it; a build has the file.
#[test]
fn materials_of_made_prefabs_follow_their_files() {
    use axiom_assets::surfaces::SurfaceMaterial;
    let (bench, mut session, [one, two]) = Bench::new("made");
    let material = session.create_material_file("", "Glow").unwrap();
    session
        .assign_material(one, Some(material.clone()))
        .unwrap();
    prefabs::apply(&mut session, one).unwrap();
    for id in [one, two] {
        session.change(|project| *project = project.stage_delete(id).unwrap().0);
    }
    let maker = session.add_cube().unwrap();
    let code = format!("fn start(ctx) {{ ctx.instantiate(\"{PATH}\"); }}");
    std::fs::write(bench.root.join("Make.rhai"), code).unwrap();
    session.change(|project| {
        project.surfaces.materials.clear();
        let make = ScriptComponent::new("Make.rhai");
        project.scripts.insert(maker, vec![make]);
    });
    let blue = SurfaceMaterial {
        tint: [0.0, 0.0, 1.0, 1.0],
        ..Default::default()
    };
    session.prepare_play().unwrap();
    session.begin_play();
    let shown =
        |session: &ProjectSession| session.shown_project().surfaces.materials[&material].tint;
    assert_ne!(shown(&session), blue.tint);
    let revision = session.revision();
    session.edit_material(&material, blue.clone()).unwrap();
    session.follow_edits();
    assert_eq!(shown(&session), blue.tint);
    assert_ne!(session.revision(), revision, "it is drawn anew");
    session.end_play().unwrap();
    // The prefab still has its old copy.
    let text = std::fs::read_to_string(bench.root.join(PATH)).unwrap();
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    let copy = file["clip"]["materials"][&material]["tint"][0].as_f64();
    assert_ne!(copy, Some(0.0));
    let out = bench.root.join("out");
    std::fs::create_dir(&out).unwrap();
    crate::system_builder::stage(session.project(), &bench.root, &out).unwrap();
    let assets = out.join("assets");
    assert!(assets.join(&material).is_file());
    let built = Project::load(&out.join("project.ascene")).unwrap();
    let play = built.for_play(&assets).unwrap().project;
    assert_eq!(play.surfaces.materials[&material].tint, blue.tint);
}

/// Asked for while a scene is on its way, a prefab opens after it.
#[test]
fn a_prefab_waits_for_the_scene() {
    let (bench, mut session, _) = Bench::new("wait");
    let main = session.path().unwrap().to_path_buf();
    session.request_open("Main.ascene", false).unwrap();
    assert!(session
        .request_prefab(PrefabRequest::Open(PATH.into()))
        .unwrap());
    assert!(session.prefab_state().is_none());
    let path = session.take_open_request().unwrap();
    assert_eq!(path, main);
    session.open(&path, &bench.root).unwrap();
    session.open_waiting_prefab().unwrap();
    assert_eq!(session.prefab_state().unwrap().path, PATH);
    session.open_waiting_prefab().unwrap();
    // The control channel leaves the order to the window.
    session.close_prefab(false).unwrap();
    session.receive_window_request();
    session
        .ask_window(WindowRequest::OpenPrefab(PATH.into()))
        .unwrap();
    let asked = session.take_window_request();
    assert!(matches!(asked, Some(WindowRequest::OpenPrefab(path)) if path == PATH));
}
