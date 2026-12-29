//! The animator controller open in the Animator window: its graph of states
//! is changed as a whole, with a step to undo, kept in memory until it is
//! saved and given to the running game at once.
use super::*;
use axiom_animation::controller::{Controller, GraphLayer, Motion, State};
use axiom_game::animator_machine::MachineView;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(super) type Graphs = BTreeMap<String, Arc<Controller>>;

#[derive(Default)]
pub(super) struct Controllers {
    open: Option<Open>,
    asked: bool,
    edits: Graphs,
    saved: Graphs,
    version: u64,
    running: Option<MachineView>,
    /// Parameters to set in the running game.
    orders: Vec<(String, f32)>,
}

struct Open {
    path: String,
    /// The object whose Animator is watched in a game.
    root: Option<u32>,
}

fn closed() -> Error {
    Error("no controller is open in the Animator window".into())
}

fn valid(path: &str) -> Result<()> {
    let settings = axiom_project::AnimatorSettings {
        controller: Some(path.to_owned()),
        ..Default::default()
    };
    settings.validate()
}

impl ProjectSession {
    pub(crate) fn controller(&self, path: &str) -> Result<Arc<Controller>> {
        match self.controllers.edits.get(path) {
            Some(edited) => Ok(edited.clone()),
            None => axiom_project::load_controller(&self.root, path),
        }
    }

    /// Open the controller of the Animator on an object, or a file, or close
    /// the window's.
    pub fn open_controller(&mut self, id: Option<u32>, path: Option<String>) -> Result<()> {
        let animators = &self.project.animators.components;
        let of = |id: &u32| animators.get(id)?.controller.clone();
        let path = match (path, id) {
            (Some(path), _) => path,
            (None, Some(id)) => of(&id).ok_or_else(|| {
                Error("the Animator has no controller: choose one or make a new one".into())
            })?,
            (None, None) => {
                self.controllers.open = None;
                self.controllers.running = None;
                return Ok(());
            }
        };
        self.controller(&path)?;
        let id = id.filter(|id| of(id).as_ref() == Some(&path));
        let mut users = animators.keys().filter(|id| of(id).as_ref() == Some(&path));
        let root = id.or_else(|| users.next().copied());
        self.controllers.open = Some(Open { path, root });
        self.controllers.asked = true;
        Ok(())
    }

    pub(crate) fn take_controller_request(&mut self) -> bool {
        std::mem::take(&mut self.controllers.asked)
    }

    /// Replace the graph of the open controller.
    pub fn set_controller(&mut self, graph: Controller) -> Result<()> {
        graph.validate()?;
        let open = self.controllers.open.as_ref().ok_or_else(closed)?;
        let path = open.path.clone();
        let before = self.controller(&path)?;
        if *before == graph {
            return Ok(());
        }
        let saved = &mut self.controllers.saved;
        saved.entry(path.clone()).or_insert_with(|| before.clone());
        self.history.record(Step::Controller(path.clone(), before));
        self.history.redo.clear();
        self.put_controller(&path, Arc::new(graph));
        Ok(())
    }

    fn put_controller(&mut self, path: &str, graph: Arc<Controller>) {
        self.controllers.edits.insert(path.to_owned(), graph);
        self.controllers.version += 1;
    }

    /// Put a graph back (undo, redo); returns what it was.
    pub(super) fn swap_controller(
        &mut self,
        path: &str,
        graph: Arc<Controller>,
    ) -> Result<Arc<Controller>> {
        let before = self.controller(path)?;
        self.put_controller(path, graph);
        Ok(before)
    }

    pub(crate) fn controller_changes(&self) -> (u64, &Graphs) {
        (self.controllers.version, &self.controllers.edits)
    }

    pub fn unsaved_controllers(&self) -> Vec<String> {
        let saved = &self.controllers.saved;
        let edits = self.controllers.edits.iter();
        edits
            .filter(|(path, graph)| saved.get(*path).is_none_or(|saved| **saved != ***graph))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// Write the changed controllers to their files.
    pub fn save_controllers(&mut self) -> Result<()> {
        for path in self.unsaved_controllers() {
            let graph = self.controller(&path)?;
            let file = axiom_assets::resolve_file(&self.root, Path::new(&path))?;
            write_controller(&file, &graph)?;
            self.controllers.saved.insert(path, graph);
            self.files_changed();
        }
        Ok(())
    }

    /// Make a controller for the Animator on an object, with a state for each
    /// of its clips, and open it. Returns the file.
    pub fn new_controller(&mut self, id: u32, path: Option<String>) -> Result<String> {
        let animators = &self.project.animators.components;
        let mut settings = animators
            .get(&id)
            .cloned()
            .ok_or_else(|| Error("the object has no Animator".into()))?;
        let free = || {
            let first = std::iter::once("Animations/Controller.acontroller".to_owned());
            let more = (2..).map(|at| format!("Animations/Controller {at}.acontroller"));
            let mut names = first.chain(more);
            names.find(|path| !self.root.join(path).exists())
        };
        let path = path.or_else(free).unwrap_or_default();
        valid(&path)?;
        let file = self.root.join(&path);
        if file.exists() {
            return Err(Error(format!("{path} already exists")));
        }
        let mut graph = Controller::default();
        let layer: &mut GraphLayer = &mut graph.layers[0];
        for clip in &settings.clips {
            let name = self
                .clip_info(clip)
                .map_or_else(|_| clip.clone(), |info| info.name);
            if layer.state(&name).is_some() {
                continue;
            }
            let at = layer.states.len();
            layer.states.push(State {
                motion: Motion::Clip(name.clone()),
                name,
                speed: 1.0,
                speed_by: None,
                looping: None,
                place: [
                    40.0 + (at % 4) as f32 * 180.0,
                    40.0 + (at / 4) as f32 * 110.0,
                ],
            });
        }
        let first = layer.states.get(settings.clip);
        layer.start = first.map(|state| state.name.clone()).unwrap_or_default();
        if let Some(folder) = file.parent() {
            let told = |error: std::io::Error| Error(error.to_string());
            std::fs::create_dir_all(folder).map_err(told)?;
            // Not outside of it by an alias.
            if !folder.canonicalize().map_err(told)?.starts_with(&self.root) {
                return Err(Error(format!("{path} is outside of the project")));
            }
        }
        write_controller(&file, &graph)?;
        self.files_changed();
        settings.controller = Some(path.clone());
        self.set_animator(id, Some(settings))?;
        self.open_controller(Some(id), None)?;
        Ok(path)
    }

    /// The object whose controller the window shows.
    pub(crate) fn watched_animator(&self) -> Option<u32> {
        self.controllers.open.as_ref()?.root
    }

    pub(crate) fn set_machine_view(&mut self, view: Option<MachineView>) {
        self.controllers.running = view;
    }

    /// Set a parameter in the running game, to try the graph.
    pub fn try_parameter(&mut self, name: &str, value: f32) -> Result<()> {
        if self.play.is_none() {
            return Err(Error("the game does not run".into()));
        }
        if !value.is_finite() {
            return Err(Error("animation values must be finite".into()));
        }
        self.controllers.orders.push((name.to_owned(), value));
        Ok(())
    }

    pub(crate) fn take_parameter_orders(&mut self) -> Vec<(String, f32)> {
        std::mem::take(&mut self.controllers.orders)
    }

    /// What the Animator window shows.
    pub fn controller_context(&self) -> Value {
        let animators = &self.project.animators.components;
        let name = |id: u32| {
            let mut nodes = self.project.scene.nodes.iter();
            nodes
                .find(|node| node.id == id)
                .map(|node| node.name.clone())
        };
        let selected = self.selected();
        let near = selected.and_then(|id| {
            let settings = animators.get(&id)?;
            Some(json!({"id": id, "name": name(id), "controller": settings.controller}))
        });
        let mut context = json!({
            "open": false,
            "in_game": self.play.is_some(),
            "near": near,
        });
        let Some(open) = &self.controllers.open else {
            return context;
        };
        let graph = match self.controller(&open.path) {
            Ok(graph) => graph,
            Err(error) => {
                context["error"] = json!(error.0);
                return context;
            }
        };
        let clips = open.root.and_then(|root| animators.get(&root));
        let clips: Vec<String> = clips
            .into_iter()
            .flat_map(|settings| &settings.clips)
            .filter_map(|path| Some(self.clip_info(path).ok()?.name))
            .collect();
        context["open"] = json!(true);
        context["path"] = json!(open.path);
        context["id"] = json!(open.root);
        context["name"] = json!(open.root.and_then(name));
        context["controller"] = json!(graph.laid_out());
        context["clips"] = json!(clips);
        context["changed"] = json!(self.unsaved_controllers().contains(&open.path));
        let running = self.controllers.running.as_ref();
        context["running"] = json!(running.filter(|_| self.play.is_some()));
        context
    }
}

fn write_controller(file: &Path, graph: &Controller) -> Result<()> {
    let bytes = graph.to_json()?;
    let temporary = file.with_extension(format!("acontroller.{}.tmp", std::process::id()));
    let written = std::fs::write(&temporary, bytes)
        .and_then(|()| std::fs::rename(&temporary, file))
        .map_err(|error| Error(error.to_string()));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_controller_is_made_changed_undone_saved_and_played() {
        let root = std::env::temp_dir().join(format!("axiom-graph-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Models")).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/gltf/skin.gltf");
        std::fs::copy(source, root.join("Models/skin.gltf")).unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        crate::authoring::models::import(&mut session, "Models/skin.gltf").unwrap();
        let prefab = "Models/skin.aprefab";
        crate::authoring::prefabs::instantiate(&mut session, prefab, None, None).unwrap();
        let animators = |session: &ProjectSession| {
            let ids = session.project().animators.components.keys().copied();
            ids.collect::<Vec<u32>>()
        };
        let id = animators(&session)[0];
        assert!(
            session.open_controller(Some(id), None).is_err(),
            "it has none"
        );
        let path = session.new_controller(id, None).unwrap();
        assert_eq!(path, "Animations/Controller.acontroller");
        assert!(session.new_controller(id, Some(path.clone())).is_err());
        assert!(session
            .new_controller(id, Some("../out.acontroller".into()))
            .is_err());
        let context = session.controller_context();
        assert_eq!(
            (&context["open"], &context["id"]),
            (&json!(true), &json!(id))
        );
        // A state for the clip of the model.
        let graph = session.controller(&path).unwrap();
        let first = &graph.layers[0].states[0];
        assert_eq!(first.motion.clips(), [first.name.as_str()]);
        assert_eq!(graph.layers[0].start, first.name);
        let mut other = (*graph).clone();
        other.layers[0].states[0].speed = 0.5;
        session.set_controller(other.clone()).unwrap();
        assert!(session.is_dirty() && session.unsaved_controllers() == [path.clone()]);
        assert!(session.undo().unwrap());
        assert_eq!(*session.controller(&path).unwrap(), *graph);
        assert!(session.redo().unwrap());
        other.layers[0].start = "Nowhere".into();
        assert!(session.set_controller(other).is_err());
        session.save_controllers().unwrap();
        assert!(session.unsaved_controllers().is_empty());
        let saved = Controller::load(&root.join(&path)).unwrap();
        assert_eq!(saved.layers[0].states[0].speed, 0.5);
        // The game is led by it.
        let mut game = session.project().start_game(&root).unwrap();
        for _ in 0..5 {
            game.advance(axiom_game::FIXED_DT).unwrap();
        }
        let status = game.game().animator_status(id).unwrap();
        assert_eq!(status.state.as_ref(), Some(&first.name));
        assert!(session.try_parameter("speed", 1.0).is_err(), "no game");
        std::fs::write(root.join(&path), "{}").unwrap();
        assert!(session.project().start_game(&root).is_err());
        session.open_controller(None, None).unwrap();
        assert_eq!(session.controller_context()["open"], false);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
