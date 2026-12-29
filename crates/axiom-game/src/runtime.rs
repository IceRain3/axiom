//! One native lifecycle for game simulation and sampled input.
use crate::{Game, GameSetup, Rules};
use axiom_core::{
    Application, ApplicationState, Engine, Error, FrameReport, Phase, Plugin, PluginContext,
    Result, Services,
};
pub use axiom_input::ControlValue;
use axiom_input::{Action, ActionMap, Binding, InputPlugin, InputState};
use axiom_scene::Scene;
use serde_json::json;

fn validate_actions(services: &Services) -> Result<()> {
    let game = services
        .get::<Game>()
        .ok_or_else(|| Error("missing game service".into()))?;
    let input = services
        .get::<InputState>()
        .ok_or_else(|| Error("missing input service".into()))?;
    // Legacy games move their player with these; scripts read them as
    // ctx.input_x / input_z when present.
    if !game.native_mode() {
        input.action("move_x")?;
        input.action("move_z")?;
    }
    Ok(())
}

/// Host-defined controls 0/1 = negative/positive X, 2/3 = negative/positive Z.
pub fn movement_map() -> ActionMap {
    ActionMap {
        version: 1,
        actions: vec![
            Action {
                name: "move_x".into(),
                bindings: vec![
                    Binding {
                        control: 0,
                        scale: -1.0,
                    },
                    Binding {
                        control: 1,
                        scale: 1.0,
                    },
                ],
            },
            Action {
                name: "move_z".into(),
                bindings: vec![
                    Binding {
                        control: 2,
                        scale: -1.0,
                    },
                    Binding {
                        control: 3,
                        scale: 1.0,
                    },
                ],
            },
        ],
    }
}

/// Default desktop keyboard plus signed gamepad left-stick X/Z slots.
pub fn gamepad_movement_map() -> ActionMap {
    let mut map = movement_map();
    map.actions[0].bindings.push(Binding {
        control: 4,
        scale: 1.0,
    });
    map.actions[1].bindings.push(Binding {
        control: 5,
        scale: -1.0,
    });
    map
}

/// Registers the actual playable Game, driven by Application after Input.
/// Compose with InputPlugin; do not install a second World for this game.
pub type SetupFn<'a> = dyn for<'w> Fn(&mut GameSetup<'w>) -> Result<()> + 'a;

pub struct GamePlugin<'a> {
    scene: &'a Scene,
    rules: &'a Rules,
    configure: Option<&'a SetupFn<'a>>,
}

impl<'a> GamePlugin<'a> {
    pub fn new(scene: &'a Scene, rules: &'a Rules) -> Self {
        Self {
            scene,
            rules,
            configure: None,
        }
    }

    pub fn with_setup(scene: &'a Scene, rules: &'a Rules, configure: &'a SetupFn<'a>) -> Self {
        Self {
            scene,
            rules,
            configure: Some(configure),
        }
    }
}

impl Plugin for GamePlugin<'_> {
    fn name(&self) -> &'static str {
        "game_runtime"
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &["input"]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        let game = Game::with_setup(self.scene, self.rules, |setup| {
            if let Some(configure) = self.configure {
                configure(setup)?;
            }
            Ok(())
        })?;
        context.service(game)?;
        context.on_phase(Phase::Start, |services, _| validate_actions(services))?;
        context.on_phase(Phase::Fixed, |services, _| {
            let (game, input) = services
                .get_pair_mut::<Game, InputState>()
                .ok_or_else(|| Error("missing game or input service".into()))?;
            game.step_sampled(input)?;
            rebind(game, input)
        })?;
        context.read_command(
            "status",
            "Observe the live playable game, not a separate verification simulation.",
            json!({"type":"object","additionalProperties":false}),
            json!({"type":"object","properties":{
                "tick":{"type":"integer","minimum":0},
                "reset_epoch":{"type":"integer","minimum":0},
                "score":{"type":"integer","minimum":0},
                "target":{"type":"integer","minimum":0},
                "won":{"type":"boolean"},
                "player_position":{"type":"array","minItems":3,"maxItems":3,"items":{"type":"number"}}
            },"required":["tick","reset_epoch","score","target","won","player_position"],"additionalProperties":false}),
            |services, input| {
                if !input.as_object().is_some_and(|object| object.is_empty()) {
                    return Err(Error("expected an empty object".into()));
                }
                let game = services
                    .get::<Game>()
                    .ok_or_else(|| Error("missing game service".into()))?;
                Ok(json!({
                    "tick":game.world().tick(),
                    "reset_epoch":game.reset_epoch(),
                    "score":game.score(),
                    "target":game.target(),
                    "won":game.won(),
                    "player_position":game.player_position()
                }))
            },
        )
    }
}

/// Give the actions the keys that scripts or the player chose.
fn rebind(game: &mut Game, input: &mut InputState) -> Result<()> {
    match game.take_action_map() {
        Some(map) => input.rebind(map),
        None => Ok(()),
    }
}

/// Convenience host for the default game and input services. Custom native
/// hosts can compose GamePlugin directly with additional plugins.
pub struct GameRuntime {
    app: Application,
}

impl GameRuntime {
    pub fn new(scene: &Scene, rules: &Rules, map: ActionMap) -> Result<Self> {
        Self::with_setup(scene, rules, map, |_| Ok(()))
    }

    pub fn with_setup(
        scene: &Scene,
        rules: &Rules,
        map: ActionMap,
        configure: impl for<'w> Fn(&mut GameSetup<'w>) -> Result<()>,
    ) -> Result<Self> {
        Self::with_plugins(scene, rules, map, configure, |_| Ok(()))
    }

    /// Compose additional trusted lifecycle plugins before sealing the host.
    /// These plugins may depend on the input and game_runtime roles.
    pub fn with_plugins(
        scene: &Scene,
        rules: &Rules,
        map: ActionMap,
        configure: impl for<'w> Fn(&mut GameSetup<'w>) -> Result<()>,
        plugins: impl FnOnce(&mut Engine) -> Result<()>,
    ) -> Result<Self> {
        let mut engine = Engine::new();
        engine
            .add(InputPlugin)?
            .add(GamePlugin::with_setup(scene, rules, &configure))?;
        engine
            .services_mut()
            .get_mut::<InputState>()
            .expect("registered input")
            .replace_map(map)?;
        plugins(&mut engine)?;
        let mut app = Application::new(engine);
        if let Err(error) = app.start() {
            let _ = app.shutdown();
            return Err(error);
        }
        Ok(Self { app })
    }

    pub fn engine(&self) -> &Engine {
        self.app.engine()
    }

    pub fn game(&self) -> &Game {
        self.engine()
            .services()
            .get::<Game>()
            .expect("registered game")
    }

    pub fn input(&self) -> &InputState {
        self.engine()
            .services()
            .get::<InputState>()
            .expect("registered input")
    }

    fn input_mut(&mut self) -> &mut InputState {
        self.app
            .engine_mut()
            .services_mut()
            .get_mut::<InputState>()
            .expect("registered input")
    }

    /// A keyboard or mouse control (device 0).
    pub fn set_control(&mut self, control: u16, value: f32) -> Result<()> {
        self.set_device_controls(0, &[ControlValue { control, value }])
    }

    /// Keyboard and mouse controls (device 0).
    pub fn set_controls(&mut self, values: &[ControlValue]) -> Result<()> {
        self.set_device_controls(0, values)
    }

    /// Controls of one device: 0 the keyboard and mouse, 1–4 gamepads.
    /// Player Inputs read their own device; the shared state (scripts
    /// without one) gets the strongest value of every device.
    pub fn set_device_controls(&mut self, device: usize, values: &[ControlValue]) -> Result<()> {
        self.require_active()?;
        let (game, input) = self
            .app
            .engine_mut()
            .services_mut()
            .get_pair_mut::<Game, InputState>()
            .ok_or_else(|| Error("missing game or input service".into()))?;
        let merged = game.set_device_controls(device, values, input.map())?;
        input.set_controls(&merged)
    }

    /// A gamepad (device 1–4) was connected or disconnected.
    pub fn set_device_connected(&mut self, device: usize, connected: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_device_connected(device, connected);
        }
    }

    pub fn clear_controls(&mut self) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.clear_keys();
        }
        self.input_mut().clear_controls();
    }

    /// The pointer over the game view this frame (Event System input).
    pub fn set_pointer(&mut self, pointer: crate::events::PointerInput) {
        let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() else {
            return;
        };
        game.set_pointer(pointer);
        // A turn of the wheel is a press like that of a key.
        if let Some(control) = game.turn_wheel(pointer.scroll) {
            for value in [1.0, 0.0] {
                // A game that ended has no use for it.
                let _ = self.set_control(control, value);
            }
        }
    }

    /// Say what the controls are called (`names[i]` is control `i`): then
    /// the player can choose keys for the actions. For games started with
    /// the input settings of a project.
    pub fn name_controls(&mut self, names: Vec<String>) -> Result<()> {
        let map = self.input().map().clone();
        let game = self.app.engine_mut().services_mut().get_mut::<Game>();
        game.ok_or_else(|| Error("missing game service".into()))?
            .name_controls(names, map)
    }

    /// A keyboard key for scripts (see [`Game::set_key`]).
    pub fn set_key(&mut self, name: &str, down: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_key(name, down);
        }
    }

    /// Release every key (the game view lost the focus).
    pub fn release_keys(&mut self) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.clear_keys();
        }
    }

    /// Values scripts saved in earlier runs.
    pub fn set_saves(&mut self, saves: std::collections::BTreeMap<String, serde_json::Value>) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_saves(saves);
        }
    }

    /// Do not catch up with ticks slower than real time (see
    /// [`Application::set_real_time`]): for windows, not for checks.
    pub fn set_real_time(&mut self, real_time: bool) {
        self.app.set_real_time(real_time);
    }

    /// Whether a failing script ends the game with its error or is switched
    /// off alone (see [`Game::set_script_errors_stop`]).
    pub fn set_script_errors_stop(&mut self, stop: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_script_errors_stop(stop);
        }
    }

    /// Whether ticks wait for background work (see
    /// [`Game::set_wait_for_background`]).
    pub fn set_wait_for_background(&mut self, wait: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_wait_for_background(wait);
        }
    }

    /// Prepare objects that join for the host (see [`Game::set_preparer`]).
    pub fn set_preparer(&mut self, preparer: crate::growth::Preparer) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_preparer(preparer);
        }
    }

    /// Another start for `random()` (see [`Game::set_random_seed`]).
    pub fn set_random_seed(&mut self, seed: u64) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.set_random_seed(seed);
        }
    }

    /// `ctx.globals` and saves of the scene before.
    pub fn restore_script_memory(&mut self, memory: crate::behaviors::ScriptMemory) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.restore_script_memory(memory);
        }
    }

    /// A click on a UI Document element (see [`Game::click_ui_document`]).
    pub fn click_ui_document(&mut self, node: u32, element: &str, toggle: Option<bool>) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.click_ui_document(node, element, toggle);
        }
    }

    /// Move an authored object while playing (see [`Game::place_node`]).
    pub fn place_node(&mut self, node: u32, local: glam::Mat4) -> Result<()> {
        self.app
            .engine_mut()
            .services_mut()
            .get_mut::<Game>()
            .ok_or_else(|| axiom_core::Error("game is not running".into()))?
            .place_node(node, local)
    }

    /// Another state of an animator controller, without a restart.
    pub fn replace_controller(
        &mut self,
        path: &str,
        graph: &std::sync::Arc<axiom_animation::controller::Controller>,
    ) {
        self.change(|game| game.replace_controller(path, graph));
    }

    /// A parameter of the controller of an object, as `ctx.set_animation`.
    pub fn set_animation_parameter(&mut self, node: u32, name: &str, value: f32) {
        self.change(|game| {
            game.set_animation_parameter(node, name, value);
        });
    }

    /// Another state of an animation clip, without a restart.
    pub fn replace_clip(
        &mut self,
        path: &str,
        clip: &std::sync::Arc<axiom_animation::model::ModelClip>,
    ) {
        self.change(|game| game.replace_clip(path, clip));
    }

    fn change(&mut self, change: impl FnOnce(&mut Game)) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            change(game);
        }
    }

    /// See [`Game::set_script_operations`].
    pub fn set_script_operations(&mut self, most: u64) {
        self.change(|game| game.set_script_operations(most));
    }

    /// See [`Game::set_sound_volumes`].
    pub fn set_sound_volumes(&mut self, volumes: std::collections::BTreeMap<String, f32>) {
        self.change(|game| game.set_sound_volumes(volumes));
    }

    /// See [`Game::set_audio_voices`].
    pub fn set_audio_voices(&mut self, voices: usize) {
        self.change(|game| game.set_audio_voices(voices));
    }

    /// See [`Game::set_view`].
    pub fn set_view(&mut self, view_projection: Option<glam::Mat4>) {
        self.change(|game| game.set_view(view_projection));
    }

    /// See [`Game::set_ready_materials`].
    pub fn set_ready_materials(&mut self, ready: Vec<String>) {
        self.change(|game| game.set_ready_materials(ready));
    }

    /// See [`Game::set_script_memory_limit`].
    pub fn set_script_memory_limit(&mut self, bytes: usize) {
        self.change(|game| game.set_script_memory_limit(bytes));
    }

    /// See [`Game::allow_network`].
    pub fn allow_network(&mut self, access: crate::NetworkAccess, game: &str) {
        self.change(|own| own.allow_network(access, game));
    }

    /// See [`Game::type_letters`].
    pub fn type_letters(&mut self, text: &str) {
        self.change(|game| game.type_letters(text));
    }

    /// See [`Game::set_saved`].
    pub fn set_saved(&mut self, values: std::collections::BTreeMap<String, crate::saves::Saved>) {
        self.change(|game| game.set_saved(values));
    }

    /// See [`Game::set_app_choices`].
    pub fn set_app_choices(&mut self, chosen: crate::app::AppChoices) {
        let pair = self.app.engine_mut().services_mut();
        if let Some((game, input)) = pair.get_pair_mut::<Game, InputState>() {
            game.set_app_choices(chosen);
            // What was read from the file was checked.
            let _ = rebind(game, input);
        }
    }

    /// See [`Game::set_window`].
    pub fn set_window(&mut self, size: [u32; 2], fullscreen: bool) {
        self.change(|game| game.set_window(size, fullscreen));
    }

    /// See [`Game::interface_at`].
    pub fn interface_at(&mut self, screen: [f32; 2]) -> Option<crate::Interface> {
        let services = self.app.engine_mut().services_mut();
        services.get_mut::<Game>()?.interface_at(screen)
    }

    /// See [`Game::edit_text`].
    pub fn edit_text(&mut self, edit: &crate::ui_edit::TextEdit) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.edit_text(edit);
        }
    }

    /// See [`Game::take_caret_request`].
    pub fn take_caret_request(&mut self) -> Option<crate::ui_edit::CaretRequest> {
        let services = self.app.engine_mut().services_mut();
        services.get_mut::<Game>()?.take_caret_request()
    }

    pub fn place_caret(&mut self, at: usize, select: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.place_caret(at, select);
        }
    }

    /// See [`Game::take_copied`].
    pub fn take_copied(&mut self) -> Option<String> {
        let services = self.app.engine_mut().services_mut();
        services.get_mut::<Game>()?.take_copied()
    }

    /// Text typed into the focused Input Field (see [`Game::type_text`]).
    pub fn type_text(&mut self, text: &str, backspaces: u32, submit: bool) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.type_text(text, backspaces, submit);
        }
    }

    /// A video or timeline request (see [`Game::media_request`]).
    pub fn media_request(&mut self, node: u32, request: crate::media::MediaRequest) {
        if let Some(game) = self.app.engine_mut().services_mut().get_mut::<Game>() {
            game.media_request(node, request);
        }
    }

    pub fn state(&self) -> ApplicationState {
        self.app.state()
    }

    pub fn advance(&mut self, elapsed_seconds: f64) -> Result<FrameReport> {
        self.change(|game| game.count_frame(elapsed_seconds, true));
        self.go(elapsed_seconds)
    }

    fn go(&mut self, elapsed_seconds: f64) -> Result<FrameReport> {
        let report = self.app.advance(elapsed_seconds)?;
        if !report.paused {
            let services = self.app.engine_mut().services_mut();
            if let Some((game, input)) = services.get_pair_mut::<Game, InputState>() {
                input.sample_frame();
                let (share, dt) = (report.alpha as f32, report.delta_seconds as f32);
                game.frame_sampled(share, dt, Some(input))?;
                rebind(game, input)?;
            }
        }
        Ok(report)
    }

    /// See [`Game::set_smooth`].
    pub fn set_smooth(&mut self, on: bool) {
        self.change(|game| game.set_smooth(on));
    }

    /// [`Self::advance`] by a host that draws nothing this time: `ctx.fps`
    /// counts what is seen.
    pub fn advance_unseen(&mut self, elapsed_seconds: f64) -> Result<FrameReport> {
        self.change(|game| game.count_frame(elapsed_seconds, false));
        self.go(elapsed_seconds)
    }

    /// Ticks since the start.
    pub fn tick(&self) -> u64 {
        self.app.tick()
    }

    pub fn pause(&mut self) -> Result<()> {
        self.app.pause()
    }

    pub fn resume(&mut self) -> Result<()> {
        self.app.resume()
    }

    /// Restore the game checkpoint, clear staged controls and discard clock
    /// debt. Restart runs immediately; application/input tick IDs remain
    /// monotonic, while the game world tick returns to its checkpoint.
    pub fn reset(&mut self) -> Result<()> {
        match self.state() {
            ApplicationState::Running => self.pause()?,
            ApplicationState::Paused => {}
            _ => return Err(Error("game runtime is not active".into())),
        }
        self.app
            .engine_mut()
            .services_mut()
            .get_mut::<Game>()
            .expect("registered game")
            .reset()?;
        self.input_mut().reset_controls();
        self.resume()
    }

    /// Persist the game data; application and input counters are host-local.
    pub fn save_session_new(&self, path: &std::path::Path) -> Result<()> {
        self.require_active()?;
        self.game().save_session_new(path)
    }

    pub fn encode_session(&self) -> Result<Vec<u8>> {
        self.require_active()?;
        self.game().encode_session()
    }

    pub fn restore_session(&mut self, bytes: &[u8]) -> Result<()> {
        self.require_active()?;
        self.app
            .engine_mut()
            .services_mut()
            .get_mut::<Game>()
            .expect("registered game")
            .restore_session(bytes)?;
        self.finish_session_load()
    }

    pub fn load_session(&mut self, path: &std::path::Path) -> Result<()> {
        self.require_active()?;
        self.app
            .engine_mut()
            .services_mut()
            .get_mut::<Game>()
            .expect("registered game")
            .load_session(path)?;
        self.finish_session_load()
    }

    fn require_active(&self) -> Result<()> {
        if !matches!(
            self.state(),
            ApplicationState::Running | ApplicationState::Paused
        ) {
            return Err(Error("game runtime is not active".into()));
        }
        Ok(())
    }

    fn finish_session_load(&mut self) -> Result<()> {
        // Clear clock debt while preserving the previous pause state.
        if self.state() == ApplicationState::Running {
            self.pause()?;
            self.resume()?;
        }
        self.input_mut().reset_controls();
        Ok(())
    }

    pub fn shutdown(&mut self) -> Result<()> {
        self.app.shutdown()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FIXED_DT;

    fn gate() -> (Scene, Rules) {
        let scene = Scene::from_json(include_bytes!("../../../testdata/scenes/gate.json")).unwrap();
        let rules =
            serde_json::from_str(include_str!("../../../testdata/games/gate.json")).unwrap();
        (scene, rules)
    }

    #[test]
    fn scripts_read_project_actions_once_per_press() {
        use crate::behaviors::ScriptSource;
        use axiom_scene::{Document, Node, Transform};
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![Node {
                id: 1,
                name: "Hero".into(),
                parent: None,
                transform: Transform::default(),
                asset: None,
            }],
        })
        .unwrap();
        let map = ActionMap {
            version: 1,
            actions: vec![Action {
                name: "jump".into(),
                bindings: vec![Binding {
                    control: 0,
                    scale: 1.0,
                }],
            }],
        };
        let script = ScriptSource {
            node: 1,
            path: "Scripts/hero.rhai".into(),
            source: "fn update(ctx) { \
                     if ctx.pressed.jump { ctx.state.jumps = (ctx.state.jumps ?? 0) + 1; } \
                     if ctx.input.jump > 0.5 { ctx.state.held = (ctx.state.held ?? 0) + 1; } \
                     if ctx.released.jump { ctx.state.ups = 1; } ctx }"
                .into(),
            ..Default::default()
        };
        let rules = Rules::physics_only(Vec::new());
        let mut runtime = GameRuntime::with_setup(&scene, &rules, map, |setup| {
            setup.set_behaviors(std::slice::from_ref(&script))
        })
        .unwrap();
        runtime.set_control(0, 1.0).unwrap();
        runtime.advance(0.5).unwrap();
        runtime.set_control(0, 0.0).unwrap();
        runtime.advance(0.1).unwrap();
        let state = runtime.game().behaviors.as_ref().unwrap().instances[0]
            .state
            .clone();
        let int = |key: &str| state.get(key).and_then(|value| value.as_int().ok());
        assert_eq!(int("jumps"), Some(1));
        assert_eq!(int("held"), Some(6), "at most six fixed steps per frame");
        assert_eq!(int("ups"), Some(1));
    }

    #[test]
    fn lifecycle_drives_real_gate_and_reset() {
        let (scene, rules) = gate();
        let mut runtime = GameRuntime::new(&scene, &rules, movement_map()).unwrap();
        let initial = runtime.game().player_position();
        runtime.set_control(1, 1.0).unwrap();
        let report = runtime.advance(1.0).unwrap();
        assert_eq!(report.fixed_steps, 6);
        assert_eq!(runtime.input().tick(), 6);
        assert_eq!(runtime.game().world().tick(), 6);
        assert!(runtime.game().player_position()[0] > initial[0]);
        runtime.pause().unwrap();
        assert_eq!(runtime.advance(10.0).unwrap().fixed_steps, 0);
        runtime.resume().unwrap();
        for _ in 0..29 {
            runtime.advance(0.1).unwrap();
        }
        assert!(runtime.game().won());
        assert_eq!(runtime.game().score(), 2);
        assert_eq!(
            runtime
                .engine()
                .observe("game_runtime.status", json!({}))
                .unwrap()["won"],
            true
        );
        runtime.reset().unwrap();
        assert_eq!(runtime.game().world().tick(), 0);
        assert_eq!(runtime.game().player_position(), initial);
        assert_eq!(runtime.game().reset_epoch(), 1);
        assert_eq!(runtime.input().control(1).unwrap(), 0.0);
        assert_eq!(runtime.advance(FIXED_DT * 0.5).unwrap().fixed_steps, 0);
        assert_eq!(runtime.advance(FIXED_DT * 0.5).unwrap().fixed_steps, 1);
        assert_eq!(runtime.game().world().tick(), 1);
        assert!(!runtime.game().won());
        runtime.shutdown().unwrap();
        assert!(runtime.advance(0.0).is_err());
        assert!(runtime.set_control(1, 1.0).is_err());
        assert!(runtime.set_controls(&[]).is_err());
    }

    fn drain(_: &[axiom_runtime::Entity], components: &mut axiom_runtime::Components, _: f64) {
        for value in components.column_mut::<i64>("health").unwrap().values_mut() {
            *value -= 1;
        }
    }

    #[test]
    fn native_game_extension_is_part_of_reset_state() {
        let (scene, rules) = gate();
        let mut runtime = GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
            setup.register_component("health", json!({"type":"integer"}), |_: &i64| Ok(()))?;
            setup.insert_component(rules.player, "health", 100_i64)?;
            setup.register_systems(&[axiom_runtime::SystemSpec {
                name: "drain",
                after: &["physics3d"],
                before: &[],
                run: drain,
            }])
        })
        .unwrap();
        let id = runtime.game().entity_for_node(rules.player).unwrap();
        let read =
            |runtime: &GameRuntime| runtime.game().world().get_component(id, "health").unwrap();
        assert_eq!(read(&runtime), json!(100));
        runtime.advance(FIXED_DT).unwrap();
        assert_eq!(read(&runtime), json!(99));
        runtime.reset().unwrap();
        assert_eq!(read(&runtime), json!(100));
        runtime.advance(FIXED_DT).unwrap();
        assert_eq!(read(&runtime), json!(99));
        runtime.shutdown().unwrap();
        assert!(
            GameRuntime::with_setup(&scene, &rules, movement_map(), |setup| {
                setup.insert_component(999_999, "health", 10_i64)
            })
            .is_err()
        );
    }

    #[test]
    fn invalid_map_and_missing_dependency_fail() {
        let (scene, rules) = gate();
        assert!(GameRuntime::new(&scene, &rules, ActionMap::default()).is_err());
        let mut engine = Engine::new();
        assert!(engine.add(GamePlugin::new(&scene, &rules)).is_err());
    }
}
