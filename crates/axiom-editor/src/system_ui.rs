//! First replaceable system plugin: native window, menu and dialogs.
use crate::i18n::{t, Language};
use crate::object_catalog::ObjectCatalog;
use crate::plugins::PluginSettings;
use crate::preferences::Preferences;
use crate::shell::Keep;
use crate::shell::{
    PreparedDeletion, ProjectSession, UiDriver, WindowRequest, PROJECT_ROLE, UI_REQUIREMENTS,
    UI_REVISION, UI_ROLE,
};
use crate::system_builder::BUILDER_ROLE;
use crate::system_scene::{
    PlayCommand, PlayState, SceneDriver, SceneView, ViewKind, ViewTextures, SCENE_ROLE,
};
use axiom_core::{Application, Error, Plugin, PluginContext, Provider, Result};
use axiom_render::gpu::{GpuContext, WindowSurface};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::{ElementState, MouseButton, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};

mod dialogs;
mod docking;
#[cfg(test)]
mod frame_cost;
use docking::EditorTab;

const GITHUB: &str = "https://github.com/IceRain3/axiom";

pub struct SystemUi;
impl Plugin for SystemUi {
    fn name(&self) -> &'static str {
        UI_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(UiDriver { run })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(SystemUi, UI_REVISION, "system_ui", 17, UI_REQUIREMENTS)
}

enum UiEvent {
    Repaint(WindowId, Instant),
    Wake(WindowId),
    /// Ask for a path in a native dialog, then create, open or save a
    /// project, or save the scene.
    ProjectDialog(FileMode),
    /// Save over the open scene (Ctrl+S); `exit` closes the editor after.
    Save {
        exit: bool,
    },
    /// Open a scene file the user chose in the Project browser.
    /// Open the scene in `Desktop::opening`.
    OpenScene,
    /// A request from the `--control-stdio` bridge is waiting.
    Control,
    /// A system dialog made progress (it may have been answered).
    Dialog,
}

fn run(app: &mut Application) -> Result<()> {
    let event_loop = EventLoop::<UiEvent>::with_user_event()
        .build()
        .map_err(|error| Error(error.to_string()))?;
    let proxy = event_loop.create_proxy();
    let control = if std::env::args().any(|arg| arg == crate::control::FLAG) {
        let wake = event_loop.create_proxy();
        Some(crate::control::Control::start(move || {
            wake.send_event(UiEvent::Control).is_ok()
        })?)
    } else {
        None
    };
    let wasm = crate::wasm_panels::WasmPanels::default();
    let dialog_waker = dialogs::waker(event_loop.create_proxy(), || UiEvent::Dialog);
    let mut desktop = Desktop {
        app,
        proxy,
        dialog: None,
        opening: None,
        after_save: None,
        dialog_waker,
        ui: Menu::with_preferences(),
        panels: Panels {
            workspace: docking::Workspace::default(),
            wasm,
        },
        main_window: None,
        settings_window: None,
        object_window: None,
        tool_windows: BTreeMap::new(),
        scene: None,
        object_catalog: None,
        control,
        last: Instant::now(),
        error: None,
        reported: None,
        title: String::new(),
    };
    event_loop
        .run_app(&mut desktop)
        .map_err(|error| Error(error.to_string()))?;
    desktop.error.map_or(Ok(()), Err)
}

/// The result of saving the open scene.
enum Saved {
    Yes,
    /// It was never saved: it needs a name first.
    NeedsName,
    No,
}

/// What a save asked for by a question goes on with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AfterSave {
    Exit,
    Project(FileMode),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileMode {
    NewProject,
    OpenProject,
    SaveProjectAs,
    /// Save the never-saved scene (Ctrl+S) under a chosen name.
    SaveScene,
}

/// Window menu: Unity's tabs and shortcuts.
const WINDOW_TABS: [(EditorTab, &str); 6] = [
    (EditorTab::Scene, "Ctrl+1"),
    (EditorTab::Game, "Ctrl+2"),
    (EditorTab::Inspector, "Ctrl+3"),
    (EditorTab::Hierarchy, "Ctrl+4"),
    (EditorTab::Explorer, "Ctrl+5"),
    (EditorTab::Console, "Ctrl+Shift+C"),
];

/// Only the filename changes; Project's existing JSON serializer is untouched.
fn scene_save_path(path: &Path) -> PathBuf {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ascene"))
    {
        return path.to_path_buf();
    }
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    let mut name = name.to_os_string();
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        && Path::new(path.file_stem().unwrap_or_default())
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("axiom"))
    {
        return path.with_extension("").with_extension("ascene");
    }
    name.push(".ascene");
    path.with_file_name(name)
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    #[default]
    General,
    Plugins,
}

struct Menu {
    pending_dialog: Option<FileMode>,
    /// A system dialog is open: the editor waits for it.
    system_dialog: bool,
    /// Why the last project action failed, for a message box.
    failure: Option<String>,
    /// Ctrl+S was requested this frame.
    pending_save: bool,
    /// Last status mirrored to the console.
    logged_status: String,
    /// Newest console entry shown in the status bar.
    status_seq: u64,
    pending_delete: Option<PreparedDeletion>,
    /// Resource deletion waiting for confirmation.
    pending_file_delete: Option<crate::authoring::files::FileDeletion>,
    /// Scene to open once the user accepts losing unsaved changes.
    pending_open: Option<PathBuf>,
    /// Scene to open after this frame.
    open_now: Option<PathBuf>,
    settings: bool,
    settings_page: SettingsPage,
    plugin_error: String,
    dark: bool,
    zoom: f32,
    language: Language,
    /// What is applied and saved of the three above.
    kept: Preferences,
    /// Where plugins (and their dictionaries) are.
    plugins_dir: PathBuf,
    /// Every window is to be drawn again: the language changed.
    redraw: bool,
    status: String,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            pending_dialog: None,
            system_dialog: false,
            failure: None,
            pending_save: false,
            logged_status: String::new(),
            status_seq: 0,
            pending_delete: None,
            pending_file_delete: None,
            pending_open: None,
            open_now: None,
            settings: false,
            settings_page: SettingsPage::General,
            plugin_error: String::new(),
            dark: true,
            zoom: 1.0,
            language: Language::default(),
            kept: Preferences::default(),
            plugins_dir: PathBuf::from("plugins"),
            redraw: false,
            status: "Готово".into(),
        }
    }
}

/// The browser receives a fixed trusted URL, never project content or shell
/// text. All platforms use the OS application association.
fn open_github() -> Result<()> {
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command
        .arg(GITHUB)
        .spawn()
        .map(|_| ())
        .map_err(|error| Error(error.to_string()))
}

impl Menu {
    /// The menu in the language, theme and scale kept from last time.
    fn with_preferences() -> Self {
        let kept = crate::preferences::file()
            .map(|file| Preferences::load(&file))
            .unwrap_or_default();
        let mut menu = Self {
            language: kept.language,
            dark: kept.dark,
            zoom: kept.zoom,
            kept,
            ..Self::default()
        };
        let problems = crate::i18n::set_language(menu.language, Some(&menu.plugins_dir));
        if !problems.is_empty() {
            menu.status = format!("Ошибка словаря плагина: {}", problems.join("; "));
        }
        menu
    }

    fn ui(
        &mut self,
        ctx: &egui::Context,
        session: &mut ProjectSession,
        canvas: &mut Canvas<'_>,
        panels: &mut Panels,
    ) {
        // The build runs in the background; its result goes to the
        // Console (and so to the status bar).
        if session.poll_build().is_none() && session.is_building() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        // Files from outside are copied in the background too.
        if crate::authoring::bring::poll(session) {
            ctx.request_repaint();
        } else if session.bringing.is_some() {
            self.status = t("Файлы копируются в проект…");
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if !self.system_dialog {
            self.history_shortcuts(ctx, session);
            self.editor_shortcuts(ctx, session, canvas, panels);
        }
        egui::TopBottomPanel::top("main_menu").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button(t("Файл"), |ui| {
                    for (label, shortcut, mode) in [
                        ("Новый проект…", "Ctrl+Shift+N", FileMode::NewProject),
                        ("Открыть проект…", "Ctrl+O", FileMode::OpenProject),
                    ] {
                        if ui
                            .add(egui::Button::new(t(label)).shortcut_text(shortcut))
                            .clicked()
                        {
                            ui.close_menu();
                            self.pending_dialog = Some(mode);
                        }
                    }
                    if ui
                        .add(egui::Button::new(t("Сохранить")).shortcut_text("Ctrl+S"))
                        .clicked()
                    {
                        ui.close_menu();
                        self.pending_save = true;
                    }
                    if ui
                        .add(
                            egui::Button::new(t("Сохранить проект как…"))
                                .shortcut_text("Ctrl+Shift+S"),
                        )
                        .clicked()
                    {
                        ui.close_menu();
                        self.pending_dialog = Some(FileMode::SaveProjectAs);
                    }
                    ui.separator();
                    if ui
                        .add(egui::Button::new(t("Настройки")).shortcut_text("Ctrl+,"))
                        .clicked()
                    {
                        self.settings = true;
                        ui.close_menu();
                    }
                    // Настройки Player Input / Build and other plugin items.
                    let entries = crate::wasm_panels::plugin_menu_entries("Файл");
                    crate::wasm_panels::menu_buttons(ui, &entries);
                });
                ui.menu_button(t("Правка"), |ui| {
                    let undo = ui.add_enabled(
                        session.can_undo(),
                        egui::Button::new(t("Отменить")).shortcut_text("Ctrl+Z"),
                    );
                    if undo.clicked() {
                        self.history(session, true);
                        ui.close_menu();
                    }
                    let redo = ui.add_enabled(
                        session.can_redo(),
                        egui::Button::new(t("Повторить")).shortcut_text("Ctrl+Y"),
                    );
                    if redo.clicked() {
                        self.history(session, false);
                        ui.close_menu();
                    }
                    let entries = crate::wasm_panels::plugin_menu_entries("Правка");
                    if !entries.is_empty() {
                        ui.separator();
                        crate::wasm_panels::menu_buttons(ui, &entries);
                    }
                    if canvas.view.is_some() {
                        ui.separator();
                        let state = canvas.play_state();
                        let play = if state == PlayState::Stopped {
                            ("Играть", PlayCommand::Play)
                        } else {
                            ("Остановить", PlayCommand::Stop)
                        };
                        for (label, shortcut, command) in [
                            (play.0, "Ctrl+P", play.1),
                            ("Пауза", "Ctrl+Shift+P", PlayCommand::Pause),
                            ("Шаг", "Ctrl+Alt+P", PlayCommand::Step),
                        ] {
                            let enabled = !matches!(command, PlayCommand::Step)
                                || state != PlayState::Stopped;
                            if ui
                                .add_enabled(
                                    enabled,
                                    egui::Button::new(t(label)).shortcut_text(shortcut),
                                )
                                .clicked()
                            {
                                self.play(session, canvas, panels, command);
                                ui.close_menu();
                            }
                        }
                    }
                });
                for name in crate::wasm_panels::plugin_menu_names(&[
                    "Файл",
                    "Правка",
                    "Окно",
                    "Помощь",
                    "О программе",
                ]) {
                    ui.menu_button(t(&name), |ui| {
                        let entries = crate::wasm_panels::plugin_menu_entries(&name);
                        crate::wasm_panels::menu_buttons(ui, &entries);
                    });
                }
                ui.menu_button(t("Окно"), |ui| {
                    for (tab, shortcut) in WINDOW_TABS {
                        if ui
                            .add(egui::Button::new(tab.title()).shortcut_text(shortcut))
                            .clicked()
                        {
                            panels.workspace.focus(tab);
                            ui.close_menu();
                        }
                    }
                    let mut extensions = crate::wasm_panels::plugin_panels();
                    for (_, title) in &mut extensions {
                        *title = t(title);
                    }
                    extensions.sort_by(|a, b| a.1.cmp(&b.1));
                    if !extensions.is_empty() {
                        ui.separator();
                    }
                    for (id, title) in extensions {
                        if ui.button(title).clicked() {
                            panels.workspace.focus(EditorTab::Panel(id));
                            ui.close_menu();
                        }
                    }
                    let entries = crate::wasm_panels::plugin_menu_entries("Окно");
                    if !entries.is_empty() {
                        ui.separator();
                        crate::wasm_panels::menu_buttons(ui, &entries);
                    }
                });
                ui.menu_button(t("Помощь"), |ui| {
                    ui.label(concat!("AXIOM Engine ", env!("CARGO_PKG_VERSION")));
                    if ui.link(GITHUB).clicked() {
                        if let Err(error) = open_github() {
                            self.status = format!("Ошибка: {error}");
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui
                        .button(t("Создать ярлык"))
                        .on_hover_text(t(crate::branding::SHORTCUT_HINT))
                        .clicked()
                    {
                        self.status = match crate::branding::create_shortcut() {
                            Ok(paths) => format!("Ярлык создан: {}", paths.join(", ")),
                            Err(error) => format!("Ярлык не создан: {error}"),
                        };
                        ui.close_menu();
                    }
                });
                self.play_toolbar(ui, session, canvas, panels);
            });
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(match (session.prefab_state(), session.path()) {
                    (Some(open), _) => open.path,
                    (None, Some(path)) => path.display().to_string(),
                    (None, None) => t("Новая сцена (не сохранена)"),
                });
                ui.separator();
                ui.label(t(&self.status));
            });
        });
        let frame = egui::Frame::central_panel(&ctx.style()).inner_margin(0.0);
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            panels.workspace.show(ui, session, canvas);
        });
        self.delete_confirmation(ctx, session);
        self.file_delete_confirmation(ctx, session);
        self.open_confirmation(ctx, session);
        self.prefab_questions(ctx, session);
        if self.system_dialog {
            // The editor keeps running while a system dialog is open, but
            // waits for its answer.
            egui::Modal::new(egui::Id::new("system_dialog")).show(ctx, |ui| {
                ui.set_max_width(360.0);
                ui.label(t("Ответьте в системном окне."));
                ui.weak(t(
                    "Если его не видно, оно может быть за окном редактора или на панели задач.",
                ));
            });
        }
    }

    fn file_delete_confirmation(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        let Some(deletion) = &self.pending_file_delete else {
            return;
        };
        let name = deletion
            .path
            .rsplit('/')
            .next()
            .unwrap_or(&deletion.path)
            .to_owned();
        let dialog = egui::Modal::new(egui::Id::new("confirm_file_deletion")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(if deletion.directory {
                t("Удалить папку?")
            } else {
                t("Удалить файл?")
            });
            ui.label(format!("«{}»", deletion.path));
            if deletion.directory {
                ui.label(t(&format!(
                    "Вместе с содержимым: файлов — {}.",
                    deletion.files
                )));
            }
            ui.label(t("Это действие нельзя отменить."));
            ui.horizontal(|ui| {
                if ui.button(t("Отмена")).clicked() {
                    Some(false)
                } else if ui.button(t("Удалить")).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        let choice = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false));
        if let Some(confirm) = choice {
            if let Some(deletion) = self.pending_file_delete.take() {
                self.status = if confirm {
                    match crate::authoring::files::commit_delete(session, &deletion) {
                        Ok(()) => format!("Удалено: {name}"),
                        Err(error) => format!("Ошибка удаления: {error}"),
                    }
                } else {
                    "Удаление отменено".into()
                };
            }
            ctx.request_repaint();
        }
    }

    fn open_confirmation(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        let Some(path) = &self.pending_open else {
            return;
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dialog = egui::Modal::new(egui::Id::new("confirm_scene_open")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(t("Несохранённые изменения"));
            ui.label(t(&format!(
                "Открыть «{name}»? Изменения текущей сцены не сохранены и будут потеряны."
            )));
            ui.horizontal(|ui| {
                if ui.button(t("Отмена")).clicked() {
                    Some(false)
                } else if ui.button(t("Открыть без сохранения")).clicked() {
                    Some(true)
                } else {
                    None
                }
            })
            .inner
        });
        let choice = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false));
        if let Some(open) = choice {
            if let Some(path) = self.pending_open.take() {
                if open {
                    self.open_now = Some(path);
                } else {
                    self.status = "Открытие отменено".into();
                    if let Err(error) = session.open_waiting_prefab() {
                        self.status = format!("Ошибка префаба: {error}");
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    /// What only the user can say about the open prefab: whether to save it
    /// before it is closed, and what to keep when the file changed.
    fn prefab_questions(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        let Some(open) = session.prefab_state() else {
            return;
        };
        let name = &open.name;
        let ask = |title: &str, text: String, answers: [&str; 3]| {
            egui::Modal::new(egui::Id::new("prefab_question")).show(ctx, |ui| {
                ui.set_max_width(440.0);
                ui.heading(t(title));
                ui.label(t(&text));
                ui.horizontal(|ui| {
                    let said =
                        answers.map(|answer| !answer.is_empty() && ui.button(t(answer)).clicked());
                    said.iter().position(|said| *said)
                })
                .inner
            })
        };
        let result = if session.prefab_request().is_some() {
            let dialog = ask(
                "Несохранённые изменения",
                format!("Сохранить изменения префаба «{name}»?"),
                ["Сохранить", "Не сохранять", "Отмена"],
            );
            let escaped = dialog.should_close().then_some(2);
            match dialog.inner.or(escaped) {
                Some(answer) => {
                    let save = [Some(true), Some(false), None][answer];
                    session.answer_prefab(save)
                }
                None => return,
            }
        } else if open.changed_outside {
            let dialog = ask(
                "Файл изменён",
                format!("Префаб «{name}» изменила другая программа. Что оставить?"),
                ["Мои правки", "Взять из файла", ""],
            );
            match dialog.inner {
                Some(0) => session.settle_prefab_file(Keep::Mine),
                Some(_) => session.settle_prefab_file(Keep::File),
                None => return,
            }
        } else {
            return;
        };
        if let Err(error) = result {
            self.status = format!("Ошибка префаба: {error}");
        }
        ctx.request_repaint();
    }

    /// ▶ ⏸ ⏭ in the middle of the menu bar, like Unity's toolbar.
    fn play_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        canvas: &mut Canvas<'_>,
        panels: &mut Panels,
    ) {
        if canvas.view.is_none() {
            return;
        }
        let state = canvas.play_state();
        let width = 3.0 * 30.0;
        let center = ui.max_rect().center().x;
        let space = center - width / 2.0 - ui.cursor().min.x;
        if space > 0.0 {
            ui.add_space(space);
        }
        let playing = state != PlayState::Stopped;
        let mut command = None;
        if ui
            .add(
                egui::Button::new("▶")
                    .selected(playing)
                    .min_size(egui::vec2(26.0, 18.0)),
            )
            .on_hover_text(if playing {
                t("Остановить (Ctrl+P)")
            } else {
                t("Играть (Ctrl+P)")
            })
            .clicked()
        {
            command = Some(if playing {
                PlayCommand::Stop
            } else {
                PlayCommand::Play
            });
        }
        if ui
            .add_enabled(
                playing,
                egui::Button::new("⏸")
                    .selected(state == PlayState::Paused)
                    .min_size(egui::vec2(26.0, 18.0)),
            )
            .on_hover_text(t("Пауза (Ctrl+Shift+P)"))
            .clicked()
        {
            command = Some(PlayCommand::Pause);
        }
        if ui
            .add_enabled(
                playing,
                egui::Button::new("⏭").min_size(egui::vec2(26.0, 18.0)),
            )
            .on_hover_text(t("Один кадр (Ctrl+Alt+P)"))
            .clicked()
        {
            command = Some(PlayCommand::Step);
        }
        if let Some(command) = command {
            self.play(session, canvas, panels, command);
        }
    }

    fn play(
        &mut self,
        session: &mut ProjectSession,
        canvas: &mut Canvas<'_>,
        panels: &mut Panels,
        command: PlayCommand,
    ) {
        if let Some(view) = canvas.view.as_deref_mut() {
            // A failure is in the status bar and the console.
            let _ = self.play_in(view, session, panels, command);
        }
    }

    fn play_in(
        &mut self,
        view: &mut dyn SceneView,
        session: &mut ProjectSession,
        panels: &mut Panels,
        command: PlayCommand,
    ) -> Result<()> {
        let was = view.play_state();
        if let Err(error) = view.play(session, command) {
            self.status = format!("Ошибка запуска игры: {error}");
            session.log(
                crate::shell::LogLevel::Error,
                "play",
                format!("Не удалось запустить игру: {error}"),
                None,
                None,
            );
            panels.workspace.focus(EditorTab::Console);
            return Err(error);
        }
        match (was, view.play_state()) {
            (PlayState::Stopped, PlayState::Playing) => {
                self.status = "Игра запущена".into();
                panels.workspace.focus(EditorTab::Game);
            }
            (_, PlayState::Stopped) if was != PlayState::Stopped => {
                self.status = "Игра остановлена".into();
                panels.workspace.focus(EditorTab::Scene);
            }
            _ => {}
        }
        Ok(())
    }

    /// Ctrl+S, Ctrl+Shift+S, Ctrl+O and Ctrl+P (play), Ctrl+Shift+P
    /// (pause), Ctrl+Alt+P (step), outside text fields.
    fn editor_shortcuts(
        &mut self,
        ctx: &egui::Context,
        session: &mut ProjectSession,
        canvas: &mut Canvas<'_>,
        panels: &mut Panels,
    ) {
        if typing(ctx) {
            return;
        }
        crate::wasm_panels::menu_shortcuts(ctx);
        let shortcut = |modifiers, key| egui::KeyboardShortcut::new(modifiers, key);
        let command = egui::Modifiers::COMMAND;
        let shift = command | egui::Modifiers::SHIFT;
        let alt = command | egui::Modifiers::ALT;
        let (save_as, save, open, new, settings, step, pause, play) = ctx.input_mut(|input| {
            (
                input.consume_shortcut(&shortcut(shift, egui::Key::S)),
                input.consume_shortcut(&shortcut(command, egui::Key::S)),
                input.consume_shortcut(&shortcut(command, egui::Key::O)),
                input.consume_shortcut(&shortcut(shift, egui::Key::N)),
                input.consume_shortcut(&shortcut(command, egui::Key::Comma)),
                input.consume_shortcut(&shortcut(alt, egui::Key::P)),
                input.consume_shortcut(&shortcut(shift, egui::Key::P)),
                input.consume_shortcut(&shortcut(command, egui::Key::P)),
            )
        });
        if save_as {
            self.pending_dialog = Some(FileMode::SaveProjectAs);
        } else if save {
            self.pending_save = true;
        }
        if open {
            self.pending_dialog = Some(FileMode::OpenProject);
        }
        if new {
            self.pending_dialog = Some(FileMode::NewProject);
        }
        if settings {
            self.settings = true;
        }
        let keys = [
            (command, egui::Key::Num1),
            (command, egui::Key::Num2),
            (command, egui::Key::Num3),
            (command, egui::Key::Num4),
            (command, egui::Key::Num5),
            (shift, egui::Key::C),
        ];
        for ((modifiers, key), (tab, _)) in keys.into_iter().zip(WINDOW_TABS) {
            if ctx.input_mut(|input| input.consume_shortcut(&shortcut(modifiers, key))) {
                panels.workspace.focus(tab);
            }
        }
        let command = if step {
            Some(PlayCommand::Step)
        } else if pause {
            Some(PlayCommand::Pause)
        } else if play {
            let playing = canvas.play_state() != PlayState::Stopped;
            Some(if playing {
                PlayCommand::Stop
            } else {
                PlayCommand::Play
            })
        } else {
            None
        };
        if let Some(command) = command {
            self.play(session, canvas, panels, command);
        }
    }

    fn history(&mut self, session: &mut ProjectSession, undo: bool) {
        let result = if undo { session.undo() } else { session.redo() };
        self.status = match (undo, result) {
            (true, Ok(true)) => "Отменено".into(),
            (false, Ok(true)) => "Повторено".into(),
            (true, Ok(false)) => "Нечего отменять".into(),
            (false, Ok(false)) => "Нечего повторять".into(),
            (_, Err(error)) => format!("Ошибка: {error}"),
        };
    }

    /// Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z outside text fields.
    fn history_shortcuts(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        if typing(ctx) {
            return;
        }
        let shortcut = |modifiers, key| egui::KeyboardShortcut::new(modifiers, key);
        let command_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let (redo, undo) = ctx.input_mut(|input| {
            let redo = input.consume_shortcut(&shortcut(command_shift, egui::Key::Z))
                || input.consume_shortcut(&shortcut(egui::Modifiers::COMMAND, egui::Key::Y));
            let undo = input.consume_shortcut(&shortcut(egui::Modifiers::COMMAND, egui::Key::Z));
            (redo, undo)
        });
        if redo {
            self.history(session, false);
        } else if undo {
            self.history(session, true);
        }
    }

    fn delete_confirmation(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        let Some(prepared) = &self.pending_delete else {
            return;
        };
        if !prepared.is_current(session) {
            self.pending_delete = None;
            self.status = "Проект изменился. Повторите удаление.".into();
            ctx.request_repaint();
            return;
        }
        let impact = prepared.impact();
        let dialog = egui::Modal::new(egui::Id::new("confirm_gameplay_deletion")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(t("Удаление изменит игровые правила"));
            ui.label(t(&format!(
                "Объектов: {} · Физических тел: {} · Дорожек: {}",
                impact.nodes.len(), impact.bodies, impact.animation_tracks
            )));
            if impact.player_removed {
                ui.label(t("Будет удалён игровой персонаж."));
            }
            if impact.pickups != 0 {
                ui.label(t(&format!("Удаляемые игровые цели: {}", impact.pickups)));
            }
            if !impact.script_rules.is_empty() {
                ui.label(t(&format!("Удаляемые правила: {}", impact.script_rules.len())));
                egui::ScrollArea::vertical().max_height(100.0).show(ui, |ui| {
                    for rule in &impact.script_rules {
                        ui.label(rule);
                    }
                });
            }
            if impact.physics_only {
                ui.label(t("Сцена перейдёт в обычный режим с оставшейся физикой, без прежней игровой цели."));
            } else {
                ui.label(t("Заданные вручную цели и пороги очков не изменятся. Победа может стать недостижимой."));
            }
            if impact.native_bindings {
                ui.label(t("Внешний нативный код может ссылаться на удаляемые объекты."));
            }
            ui.label(t("Файлы ресурсов не удаляются."));
            ui.horizontal(|ui| {
                if ui.button(t("Отмена")).clicked() {
                    Some(false)
                } else if ui.button(t("Удалить")).clicked() {
                    Some(true)
                } else {
                    None
                }
            }).inner
        });
        let choice = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false));
        if let Some(confirm) = choice {
            if let Some(prepared) = self.pending_delete.take() {
                self.status = if confirm {
                    match session.commit_delete(prepared) {
                        Ok(()) => "Объект удалён; игровые правила изменены".into(),
                        Err(error) => format!("Ошибка удаления: {error}"),
                    }
                } else {
                    "Удаление отменено".into()
                };
            }
            ctx.request_repaint();
        }
    }

    /// The settings window has its own native surface and egui context.
    /// Panels use the available client area rather than a fixed inner dialog.
    fn settings_ui(
        &mut self,
        ctx: &egui::Context,
        plugins: &mut PluginSettings,
        wasm: &mut crate::wasm_panels::WasmPanels,
    ) {
        egui::TopBottomPanel::bottom("settings_footer").show(ctx, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t("Закрыть")).clicked() {
                    self.settings = false;
                }
            });
        });
        egui::SidePanel::left("settings_navigation")
            .resizable(false)
            .exact_width(164.0)
            .show(ctx, |ui| {
                ui.heading(t("Настройки"));
                ui.add_space(12.0);
                ui.selectable_value(&mut self.settings_page, SettingsPage::General, t("Общие"));
                ui.selectable_value(&mut self.settings_page, SettingsPage::Plugins, t("Плагины"));
            });
        egui::CentralPanel::default().show(ctx, |ui| match self.settings_page {
            SettingsPage::General => {
                ui.heading(t("Общие"));
                ui.add_space(8.0);
                if ui.checkbox(&mut self.dark, t("Тёмная тема")).changed() {
                    ctx.set_visuals(if self.dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                }
                if ui
                    .add(egui::Slider::new(&mut self.zoom, 0.8..=1.5).text(t("Масштаб интерфейса")))
                    .changed()
                {
                    ctx.set_zoom_factor(self.zoom);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    // Both words, for who cannot read the current one.
                    ui.label("Язык · Language");
                    egui::ComboBox::from_id_salt("language")
                        .selected_text(self.language.name())
                        .show_ui(ui, |ui| {
                            for language in Language::ALL {
                                ui.selectable_value(&mut self.language, language, language.name());
                            }
                        });
                });
            }
            SettingsPage::Plugins => self.plugin_page(ui, plugins, wasm),
        });
        // Dragging the scale is kept once, when it is let go.
        if !ctx.input(|input| input.pointer.any_down()) {
            self.keep_preferences();
        }
    }

    /// Use and save the language, theme and scale chosen in Settings.
    fn keep_preferences(&mut self) {
        let chosen = Preferences {
            language: self.language,
            dark: self.dark,
            zoom: self.zoom,
        };
        if chosen == self.kept {
            return;
        }
        if chosen.language != self.kept.language {
            crate::i18n::set_language(chosen.language, Some(&self.plugins_dir));
            self.redraw = true;
        }
        if let Some(Err(error)) = crate::preferences::file().map(|file| chosen.save(&file)) {
            self.status = format!("Настройки не сохранены: {error}");
        }
        self.kept = chosen;
    }

    fn plugin_page(
        &mut self,
        ui: &mut egui::Ui,
        plugins: &mut PluginSettings,
        wasm: &mut crate::wasm_panels::WasmPanels,
    ) {
        ui.heading(t("Плагины"));
        ui.label(t("Системные плагины обязательны и всегда включены."));
        if plugins.restart_required() {
            ui.label(t("Перезапустите AXIOM, чтобы применить изменения."));
        }
        if !self.plugin_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, t(&self.plugin_error));
        }
        ui.add_space(8.0);
        ui.separator();
        let mut change = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for entry in plugins.entries() {
                    ui.push_id(entry.info.role, |ui| {
                        ui.horizontal_top(|ui| {
                            // Reserve the switch column; names take the remaining
                            // width on every resize, not the full horizontal row.
                            let details_width = (ui.available_width() - 112.0).max(0.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(details_width, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(details_width);
                                    let name = match entry.info.role {
                                        UI_ROLE => "Окно и меню",
                                        PROJECT_ROLE => "Служба проекта",
                                        SCENE_ROLE => "Сцена",
                                        BUILDER_ROLE => "Сборка",
                                        crate::system_agent::AGENT_ROLE => "ИИ-агент",
                                        role => role,
                                    };
                                    ui.strong(t(name));
                                    ui.small(format!(
                                        "{} · v{} · API {}",
                                        entry.info.implementation,
                                        entry.info.implementation_version,
                                        entry.info.revision
                                    ));
                                    ui.small(if entry.system {
                                        t("Системный · всегда включён")
                                    } else if entry.active != entry.enabled {
                                        t("Изменение после перезапуска")
                                    } else if entry.active {
                                        t("Пользовательский · активен")
                                    } else {
                                        t("Пользовательский · отключён")
                                    });
                                    if let Some(note) =
                                        crate::wasm_panels::role_note(entry.info.role)
                                    {
                                        ui.small(t(&note));
                                    }
                                },
                            );
                            let mut enabled = entry.enabled;
                            let response = ui
                                .add_enabled_ui(!entry.system, |ui| toggle(ui, &mut enabled))
                                .inner;
                            if response.changed() {
                                change = Some((entry.info.role, enabled));
                            }
                            ui.small(if enabled { t("Вкл") } else { t("Выкл") });
                        });
                        ui.add_space(4.0);
                        ui.separator();
                    });
                }
                if plugins.entries().iter().all(|entry| entry.system) {
                    ui.small(t("Дополнительные встроенные плагины не подключены."));
                }
                wasm.settings(ui);
            });
        if let Some((role, enabled)) = change {
            self.plugin_error = match plugins.set_enabled(role, enabled) {
                Ok(()) => String::new(),
                Err(error) => format!("Не удалось изменить состояние: {error}"),
            };
            ui.ctx().request_repaint();
        }
    }

    /// Ask for a path in a native dialog owned by `parent` and run `mode`.
    /// Run a project action at a path picked in its dialog; a failure is
    /// also left in `failure` to be shown in a message box.
    fn project_action(&mut self, mode: FileMode, path: PathBuf, session: &mut ProjectSession) {
        if mode == FileMode::SaveScene {
            // A scene refers to resources by paths inside the project.
            let root = session.root().to_path_buf();
            let inside = path
                .parent()
                .and_then(|folder| folder.canonicalize().ok())
                .is_some_and(|folder| folder.starts_with(&root));
            if !inside {
                self.status = "Сцена не сохранена: выберите папку внутри проекта".into();
                self.failure = Some(format!(
                    "Сцена сохраняется внутри папки проекта:\n{}",
                    root.display()
                ));
                return;
            }
        }
        self.run_project_action(mode, path, session);
        if let Some(error) = self.status.strip_prefix("Ошибка: ") {
            self.failure = Some(error.to_owned());
        }
    }

    fn run_project_action(&mut self, mode: FileMode, path: PathBuf, session: &mut ProjectSession) {
        use crate::authoring::projects;
        let result = match mode {
            FileMode::NewProject => projects::new_project(session, &path),
            FileMode::OpenProject => {
                let path = path.canonicalize().unwrap_or(path);
                let folder = projects::project_folder(&path);
                let recent = projects::Recent::load();
                projects::open_project(session, &folder, recent.scene_of(&folder))
            }
            FileMode::SaveProjectAs => projects::save_project_as(session, &path),
            FileMode::SaveScene => session.save_as(&scene_save_path(&path)),
        };
        self.status = match result {
            Ok(()) => {
                remember_project(session);
                let name = projects::project_name(&projects::project_folder(session.root()));
                match mode {
                    FileMode::NewProject => format!("Создан проект «{name}»"),
                    FileMode::OpenProject => format!("Открыт проект «{name}»"),
                    FileMode::SaveProjectAs => format!("Проект сохранён как «{name}»"),
                    FileMode::SaveScene => "Сцена сохранена".into(),
                }
            }
            Err(error) => format!("Ошибка: {error}"),
        };
    }
}

/// Remember the open project and scene for File → Open Project and the
/// next start.
fn remember_project(session: &ProjectSession) {
    let _ = crate::authoring::projects::Recent::load().remember(session.root(), session.path());
}

fn tool_window_title(tab: EditorTab) -> String {
    let app = if is_window_tab(tab) {
        "AXIOM Engine"
    } else {
        "AXIOM"
    };
    format!("{app} — {}", tab.title())
}

/// A plugin panel that lives in its own OS window (Player Input, Build).
fn is_window_tab(tab: EditorTab) -> bool {
    matches!(tab, EditorTab::Panel(id) if crate::wasm_panels::is_window_panel(id))
}

/// Whether a text field has keyboard focus (other focused widgets, such as
/// the Scene View, still let editor shortcuts through).
pub(crate) fn typing(ctx: &egui::Context) -> bool {
    let game: Option<egui::Id> = ctx.data(|data| data.get_temp(game_typing())).flatten();
    ctx.memory(|memory| memory.focused())
        .is_some_and(|id| game == Some(id) || egui::TextEdit::load_state(ctx, id).is_some())
}

/// Where the Game view keeps its own id while an Input Field of the game is
/// typed into: Ctrl+V and Delete are then the game's.
pub(crate) fn game_typing() -> egui::Id {
    egui::Id::new("axiom game typing")
}

/// A real on/off switch; disabled controls do not mutate their value.
pub(crate) fn toggle(ui: &mut egui::Ui, enabled: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(38.0, 21.0), egui::Sense::click());
    if ui.is_enabled() && response.clicked() {
        *enabled = !*enabled;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        let fill = if *enabled && ui.is_enabled() {
            ui.visuals().selection.bg_fill
        } else if *enabled {
            egui::Color32::from_gray(94)
        } else {
            visuals.bg_fill
        };
        let radius = rect.height() / 2.0;
        ui.painter().rect_filled(rect, radius, fill);
        let x = if *enabled {
            rect.right() - radius
        } else {
            rect.left() + radius
        };
        ui.painter().circle_filled(
            egui::pos2(x, rect.center().y),
            radius - 3.0,
            visuals.fg_stroke.color,
        );
    }
    response
}

/// What a window's UI can reach while it is drawn: the shared scene
/// provider (Scene and Game tabs) and that window's view textures.
struct Canvas<'a> {
    view: Option<&'a mut (dyn SceneView + 'static)>,
    textures: &'a mut ViewTextures,
}

impl Canvas<'_> {
    fn play_state(&self) -> PlayState {
        self.view
            .as_deref()
            .map_or(PlayState::Stopped, |view| view.play_state())
    }
}

fn earliest_repaint(previous: Option<Instant>, when: Instant) -> Instant {
    previous.map_or(when, |previous| previous.min(when))
}

/// When a window is drawn. The system tells of windows to draw one by one, and
/// on Windows always of the same one first while it wants more: each beat of
/// the editor draws every window that wants it once instead.
#[derive(Debug, Default)]
struct FrameTurn {
    wanted: std::cell::Cell<bool>,
    /// A window whose screen takes no frames (locked, asleep) holds up the
    /// others no more than now and then.
    rests_until: Option<Instant>,
}

impl FrameTurn {
    const STALL: Duration = Duration::from_millis(250);
    const REST: Duration = Duration::from_secs(3);

    fn wanted() -> Self {
        let turn = Self::default();
        turn.wanted.set(true);
        turn
    }

    /// Whether it is drawn in the beat that begins now.
    fn take(&mut self, now: Instant) -> bool {
        if self.rests_until.is_some_and(|until| now < until) {
            return false;
        }
        self.rests_until = None;
        self.wanted.replace(false)
    }

    /// Its frame waited so long for the screen.
    fn waited(&mut self, now: Instant, waited: Duration) {
        self.rests_until = (waited >= Self::STALL).then(|| now + Self::REST);
    }

    /// When a resting window is to be looked at again.
    fn due(&self) -> Option<Instant> {
        self.rests_until.filter(|_| self.wanted.get())
    }
}

/// The game goes on this long after its last beat when no window is drawn.
const LONGEST_BEAT: Duration = Duration::from_millis(33);

/// Independent top-level OS window. Each surface has its own painter, input
/// and repaint deadline. The authoring services remain shared by the host.
struct NativeUiWindow {
    painter: egui_wgpu::Renderer,
    surface: WindowSurface,
    textures: ViewTextures,
    /// Kept alive for the placeholder view textures.
    _placeholder: wgpu::TextureView,
    input: egui_winit::State,
    context: egui::Context,
    window: Arc<Window>,
    repaint: Option<Instant>,
    cursor: Option<PhysicalPosition<f64>>,
    /// Files are dragged over the window, and those that were dropped on it.
    files_over: bool,
    files_dropped: Vec<PathBuf>,
    turn: FrameTurn,
    /// When the panels are to be asked again, whatever the frames drawn
    /// until then want.
    panels_due: Option<Instant>,
}

impl NativeUiWindow {
    fn new(
        event_loop: &ActiveEventLoop,
        proxy: &EventLoopProxy<UiEvent>,
        attributes: WindowAttributes,
        dark: bool,
        zoom: f32,
        gpu: Option<&GpuContext>,
    ) -> Result<Self> {
        let window = Arc::new(
            event_loop
                .create_window(crate::branding::window(attributes))
                .map_err(|error| Error(error.to_string()))?,
        );
        // Every window shares one device so the Scene and Game textures can
        // be shown in any of them.
        let surface = match gpu {
            Some(gpu) => WindowSurface::shared(gpu, window.clone())?,
            None => pollster::block_on(WindowSurface::new(window.clone()))?,
        };
        let context = egui::Context::default();
        let id = window.id();
        let repaint_proxy = proxy.clone();
        context.set_request_repaint_callback(move |info| {
            if let Some(when) = Instant::now().checked_add(info.delay) {
                let _ = repaint_proxy.send_event(UiEvent::Repaint(id, when));
            }
        });
        context.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        context.set_zoom_factor(zoom);
        let input = egui_winit::State::new(
            context.clone(),
            egui::ViewportId::ROOT,
            window.as_ref(),
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        let mut painter =
            egui_wgpu::Renderer::new(surface.device(), surface.format(), None, 1, false);
        let placeholder = surface
            .device()
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("AXIOM view placeholder"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let textures = ViewTextures::new([ViewKind::Scene, ViewKind::Game].map(|kind| {
            (
                kind,
                painter.register_native_texture(
                    surface.device(),
                    &placeholder,
                    wgpu::FilterMode::Linear,
                ),
            )
        }));
        window.request_redraw();
        Ok(Self {
            painter,
            surface,
            textures,
            _placeholder: placeholder,
            input,
            context,
            window,
            repaint: None,
            cursor: None,
            files_over: false,
            files_dropped: Vec::new(),
            turn: FrameTurn::wanted(),
            panels_due: None,
        })
    }

    /// Draw it in the next beat.
    fn want(&self) {
        self.turn.wanted.set(true);
        self.window.request_redraw();
    }

    fn apply_appearance(&self, dark: bool, zoom: f32) {
        self.context.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        self.context.set_zoom_factor(zoom);
        self.want();
    }

    /// Run the UI, render the Scene/Game views it showed, then paint.
    fn draw(
        &mut self,
        mut scene: Option<&mut Box<dyn SceneView>>,
        mut ui: impl FnMut(&egui::Context, &mut Canvas<'_>),
    ) -> Result<()> {
        if self.window.inner_size().width == 0 || self.window.inner_size().height == 0 {
            self.repaint = None;
            return Ok(());
        }
        if self.files_over {
            self.follow_files();
        }
        if self.files_over || !self.files_dropped.is_empty() {
            let _ = crate::file_drops::take_place(&self.context);
        }
        let window = &self.window;
        let input = &mut self.input;
        let painter = &mut self.painter;
        let surface = &mut self.surface;
        let textures = &mut self.textures;
        let context = &self.context;
        let output = context.run(input.take_egui_input(window), |ctx| {
            let mut canvas = Canvas {
                view: scene.as_mut().map(|view| &mut ***view),
                textures: &mut *textures,
            };
            ui(ctx, &mut canvas)
        });
        input.handle_platform_output(window, output.platform_output);
        // The Game tab holds the cursor for scripts that lock it.
        for command in output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .into_iter()
            .flat_map(|viewport| &viewport.commands)
        {
            use winit::window::CursorGrabMode;
            let egui::ViewportCommand::CursorGrab(grab) = command else {
                continue;
            };
            let _ = if *grab == egui::viewport::CursorGrab::None {
                window.set_cursor_grab(CursorGrabMode::None)
            } else {
                window
                    .set_cursor_grab(CursorGrabMode::Locked)
                    .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
            };
        }
        let repaint = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        // Render the views this window shows before its UI samples them.
        let mut view_error = None;
        for (kind, size) in textures.take_requests() {
            let (Some(view), Some(id)) = (scene.as_mut(), textures.id(kind)) else {
                continue;
            };
            match view.render_view(kind, size) {
                Ok(target) => painter.update_egui_texture_from_wgpu_texture(
                    surface.device(),
                    target,
                    wgpu::FilterMode::Linear,
                    id,
                ),
                Err(error) => view_error = Some(error),
            }
        }
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: surface.size(),
            pixels_per_point: output.pixels_per_point,
        };
        // Apply texture updates before acquiring the surface, even on a skipped
        // frame. The next frame can reuse the same font atlas.
        for (id, delta) in &output.textures_delta.set {
            painter.update_texture(surface.device(), surface.queue(), *id, delta);
        }
        let (presented, waited) = surface.paint_timed(|device, queue, encoder, view| {
            let extra = painter.update_buffers(device, queue, encoder, &jobs, &screen);
            queue.submit(extra);
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("AXIOM system UI"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            painter.render(&mut pass.forget_lifetime(), &jobs, &screen);
            Ok(())
        })?;
        for id in &output.textures_delta.free {
            painter.free_texture(id);
        }
        self.turn.waited(Instant::now(), waited);
        self.repaint = if presented {
            repaint
        } else {
            Some(Instant::now() + Duration::from_millis(32))
        };
        if self.files_over {
            // Nothing else tells that they are moved.
            self.schedule_repaint(Instant::now() + Duration::from_millis(30));
        }
        match view_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Let the widgets know where the cursor is while files are dragged.
    fn follow_files(&mut self) {
        if let Some(at) = crate::file_drops::cursor(&self.window) {
            self.cursor = Some(at);
        }
        if let Some(point) = self.cursor_point() {
            let events = &mut self.input.egui_input_mut().events;
            events.push(egui::Event::PointerMoved(point));
        }
    }

    /// Take files dropped on the window into the project, after the frame
    /// that found out what they were dropped on.
    fn bring_files(&mut self, session: &mut ProjectSession) {
        if self.files_dropped.is_empty() {
            return;
        }
        let files = std::mem::take(&mut self.files_dropped);
        let started = match crate::file_drops::take_place(&self.context) {
            Some(place) => crate::authoring::bring::start(session, files, place),
            None => Err(Error(
                "drop files on the Project window or models into the scene".into(),
            )),
        };
        if let Err(error) = started {
            session.log(
                crate::shell::LogLevel::Warning,
                "files",
                error.0,
                None,
                None,
            );
        }
        self.want();
    }

    fn cursor_point(&self) -> Option<egui::Pos2> {
        let cursor = self.cursor?;
        let scale = self.context.pixels_per_point();
        Some(egui::pos2(cursor.x as f32 / scale, cursor.y as f32 / scale))
    }

    fn process_event(&mut self, event: &WindowEvent) {
        if let WindowEvent::CursorMoved { position, .. } = event {
            self.cursor = Some(*position);
        }
        match event {
            WindowEvent::HoveredFile(_) => self.files_over = true,
            WindowEvent::HoveredFileCancelled => self.files_over = false,
            WindowEvent::DroppedFile(path) => {
                self.files_over = false;
                self.files_dropped.push(path.clone());
                self.follow_files();
            }
            _ => {}
        }
        crate::system_scene::PhysicalKeys::note(&self.context, event);
        let response = self.input.on_window_event(&self.window, event);
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            let size = self.window.inner_size();
            self.surface.resize(size.width, size.height);
            self.want();
        } else if response.repaint {
            self.want();
        }
    }

    fn schedule_repaint(&mut self, when: Instant) {
        self.repaint = Some(earliest_repaint(self.repaint, when));
    }

    fn repaint_deadline(
        &mut self,
        now: Instant,
        proxy: &EventLoopProxy<UiEvent>,
    ) -> Option<Instant> {
        let due = [self.repaint, self.panels_due, self.turn.due()]
            .into_iter()
            .flatten()
            .min();
        if due.is_some_and(|time| time <= now) {
            self.repaint = None;
            self.panels_due = None;
            self.turn.rests_until = None;
            // A user event wakes winit even when a redraw request made just
            // before sleeping would otherwise wait for another OS event.
            let _ = proxy.send_event(UiEvent::Wake(self.window.id()));
            return None;
        }
        due
    }
}

struct Panels {
    workspace: docking::Workspace,
    wasm: crate::wasm_panels::WasmPanels,
}

impl Panels {
    fn tool_ui(
        &mut self,
        tab: EditorTab,
        ui: &mut egui::Ui,
        session: &mut ProjectSession,
        canvas: &mut Canvas<'_>,
    ) {
        docking::tab_ui(tab, ui, session, canvas);
    }
}

fn desktop_point(window: &NativeUiWindow, point: egui::Pos2) -> Option<PhysicalPosition<i32>> {
    let origin = window.window.inner_position().ok()?;
    let scale = window.context.pixels_per_point();
    Some(PhysicalPosition::new(
        origin.x.saturating_add((point.x * scale).round() as i32),
        origin.y.saturating_add((point.y * scale).round() as i32),
    ))
}

fn local_point(window: &NativeUiWindow, point: PhysicalPosition<i32>) -> Option<egui::Pos2> {
    let origin = window.window.inner_position().ok()?;
    let scale = window.context.pixels_per_point();
    let x = (point.x as f32 - origin.x as f32) / scale;
    let y = (point.y as f32 - origin.y as f32) / scale;
    let size = window.window.inner_size();
    let rect = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(size.width as f32 / scale, size.height as f32 / scale),
    );
    let point = egui::pos2(x, y);
    rect.contains(point).then_some(point)
}

fn apply_delete_request(session: &mut ProjectSession, menu: &mut Menu) -> bool {
    let Some(request) = session.take_delete_request() else {
        return false;
    };
    if menu.pending_delete.is_some() {
        return false;
    }
    menu.status = match session.prepare_delete(request) {
        Ok(prepared) if prepared.impact().requires_confirmation() => {
            menu.pending_delete = Some(prepared);
            "Подтвердите изменение игровых правил".into()
        }
        Ok(prepared) => match session.commit_delete(prepared) {
            Ok(()) => "Объект удалён".into(),
            Err(error) => format!("Ошибка удаления: {error}"),
        },
        Err(error) => format!("Ошибка удаления: {error}"),
    };
    true
}

/// File deletion and scene opening requested through `project_session.*`.
fn apply_file_requests(session: &mut ProjectSession, menu: &mut Menu) -> bool {
    let mut changed = false;
    if let Some(path) = session.take_file_delete_request() {
        changed = true;
        if menu.pending_file_delete.is_none() {
            match crate::authoring::files::prepare_delete(session, &path) {
                Ok(deletion) => menu.pending_file_delete = Some(deletion),
                Err(error) => menu.status = format!("Нельзя удалить: {error}"),
            }
        }
    }
    if let Some(path) = session.take_open_request() {
        changed = true;
        if session.is_dirty() {
            menu.pending_open = Some(path);
        } else {
            menu.open_now = Some(path);
        }
    }
    changed
}

/// The scene that was asked for and is not open yet; an error while the
/// editor asks about unsaved changes.
fn asked_scene(
    session: &mut ProjectSession,
    menu: &mut Menu,
    opening: &mut Option<PathBuf>,
) -> Result<Option<PathBuf>> {
    apply_file_requests(session, menu);
    if menu.pending_open.is_some() {
        return Err(Error(
            "the editor asks whether to open another scene and lose the changes; answer it first"
                .into(),
        ));
    }
    let before = opening.take();
    Ok(menu.open_now.take().or(before))
}

fn session_stamp(session: &ProjectSession) -> (u64, Vec<u32>, Option<PathBuf>) {
    (
        session.revision(),
        session.selection().to_vec(),
        session
            .selected_file()
            .map(|file| file.relative_path.clone()),
    )
}

struct Desktop<'a> {
    app: &'a mut Application,
    proxy: EventLoopProxy<UiEvent>,
    /// The system dialog being shown; the editor keeps running meanwhile.
    dialog: Option<dialogs::Pending>,
    /// The scene to open next.
    opening: Option<PathBuf>,
    /// What follows once a never-saved scene has been named and saved.
    after_save: Option<AfterSave>,
    dialog_waker: std::task::Waker,
    ui: Menu,
    panels: Panels,
    main_window: Option<NativeUiWindow>,
    settings_window: Option<NativeUiWindow>,
    object_window: Option<NativeUiWindow>,
    tool_windows: BTreeMap<EditorTab, NativeUiWindow>,
    /// The Scene/Game provider, shared by every window on one GPU device.
    scene: Option<Box<dyn SceneView>>,
    object_catalog: Option<ObjectCatalog>,
    control: Option<crate::control::Control>,
    last: Instant,
    error: Option<Error>,
    /// The last error of a frame that was told about.
    reported: Option<String>,
    /// Main window title (scene name and unsaved mark).
    title: String,
}

impl Desktop<'_> {
    fn main_parent(&self) -> Option<Arc<Window>> {
        self.main_window.as_ref().map(|main| main.window.clone())
    }

    /// Show a system dialog and look at it once (it may answer at once).
    fn open_dialog(&mut self, event_loop: &ActiveEventLoop, dialog: dialogs::Pending) {
        self.dialog = Some(dialog);
        self.ui.system_dialog = true;
        self.poll_dialog(event_loop);
        self.redraw_authoring();
    }

    /// Start a project dialog: confirm losing changes, then ask for a path.
    fn project_dialog(&mut self, event_loop: &ActiveEventLoop, mode: FileMode) {
        if self.dialog.is_some() {
            return;
        }
        let dirty = self
            .app
            .engine()
            .services()
            .get::<ProjectSession>()
            .is_some_and(ProjectSession::is_dirty);
        if matches!(mode, FileMode::NewProject | FileMode::OpenProject) && dirty {
            let parent = self.main_parent();
            let dialog = dialogs::save_first(mode, &self.scene_name(), parent.as_deref());
            self.open_dialog(event_loop, dialog);
        } else {
            self.choose(event_loop, mode);
        }
    }

    /// The open scene's file name, for questions.
    fn scene_name(&self) -> String {
        self.app
            .engine()
            .services()
            .get::<ProjectSession>()
            .and_then(|session| session.path())
            .and_then(|path| path.file_name())
            .map_or_else(
                || t("Новая сцена"),
                |name| name.to_string_lossy().into_owned(),
            )
    }

    /// Ask for the path of a project action in a system dialog.
    fn choose(&mut self, event_loop: &ActiveEventLoop, mode: FileMode) {
        use crate::authoring::projects;
        let parent = self.main_parent();
        let Some(session) = self.app.engine().services().get::<ProjectSession>() else {
            return;
        };
        let root = session.root().to_path_buf();
        let project = projects::project_folder(&root);
        let project_name = projects::project_name(&project);
        let start = dialogs::Start {
            root: &root,
            project: &project,
            project_name: &project_name,
        };
        let dialog = dialogs::choose(mode, &start, parent.as_deref());
        self.open_dialog(event_loop, dialog);
    }

    /// Save the open scene with the plugins' data.
    fn save_scene(&mut self) -> Saved {
        let playing = self
            .scene
            .as_ref()
            .is_some_and(|view| view.play_state() != PlayState::Stopped);
        let engine = self.app.engine_mut();
        let exported = crate::wasm_panels::export_data(engine);
        let Some(session) = engine.services_mut().get_mut::<ProjectSession>() else {
            return Saved::No;
        };
        if session.in_prefab() {
            return match session.save_prefab() {
                Ok(()) => {
                    self.ui.status = "Префаб сохранён".into();
                    Saved::Yes
                }
                Err(error) => {
                    self.ui.status = format!("Ошибка сохранения: {error}");
                    Saved::No
                }
            };
        }
        if playing {
            self.ui.status = "Нельзя сохранить во время игры: остановите её (Ctrl+P)".into();
            return Saved::No;
        }
        if session.path().is_none() {
            return Saved::NeedsName;
        }
        if let Some(data) = exported {
            if let Err(error) = session.set_plugin_data(data) {
                self.ui.status = format!("Ошибка данных плагинов: {error}");
            }
        }
        match session.save() {
            Ok(()) => {
                remember_project(session);
                self.ui.status = "Сцена сохранена".into();
                Saved::Yes
            }
            Err(error) => {
                self.ui.status = format!("Ошибка сохранения: {error}");
                Saved::No
            }
        }
    }

    /// Save, then go on with `then` (naming a never-saved scene first).
    fn save_then(&mut self, event_loop: &ActiveEventLoop, then: AfterSave) {
        // An open prefab goes first; the scene may have nothing to save.
        let services = self.app.engine_mut().services_mut();
        if let Some(session) = services.get_mut::<ProjectSession>() {
            if session.in_prefab() {
                if let Err(error) = session.close_prefab(true) {
                    self.ui.status = format!("Ошибка сохранения: {error}");
                    let parent = self.main_parent();
                    let dialog = dialogs::error(&self.ui.status.clone(), parent.as_deref());
                    self.open_dialog(event_loop, dialog);
                    return;
                }
                if !session.is_dirty() {
                    self.after_saving(event_loop, then);
                    return;
                }
            }
        }
        match self.save_scene() {
            Saved::Yes => self.after_saving(event_loop, then),
            Saved::NeedsName => {
                self.after_save = Some(then);
                self.choose(event_loop, FileMode::SaveScene);
            }
            Saved::No => {
                if self.ui.status.starts_with("Ошибка") {
                    let parent = self.main_parent();
                    let dialog = dialogs::error(&self.ui.status.clone(), parent.as_deref());
                    self.open_dialog(event_loop, dialog);
                }
            }
        }
    }

    fn after_saving(&mut self, event_loop: &ActiveEventLoop, then: AfterSave) {
        match then {
            AfterSave::Exit => self.quit(event_loop),
            AfterSave::Project(mode) => self.choose(event_loop, mode),
        }
    }

    /// Act on the system dialog's answer, if it has one.
    fn poll_dialog(&mut self, event_loop: &ActiveEventLoop) {
        let Some(pending) = &mut self.dialog else {
            return;
        };
        let Some(answer) = pending.poll(&self.dialog_waker) else {
            return;
        };
        let step = pending.step;
        self.dialog = None;
        self.ui.system_dialog = false;
        match (step, answer) {
            // Да: save, then go on; Нет: go on; Отмена: stay.
            (dialogs::Step::SaveFirst(mode), dialogs::Answer::Yes) => {
                self.save_then(event_loop, AfterSave::Project(mode))
            }
            (dialogs::Step::SaveFirst(mode), dialogs::Answer::No) => self.choose(event_loop, mode),
            (dialogs::Step::SaveFirst(_), _) => self.ui.status = "Отменено".into(),
            (dialogs::Step::Exit, dialogs::Answer::Yes) => {
                self.save_then(event_loop, AfterSave::Exit)
            }
            (dialogs::Step::Exit, dialogs::Answer::No) => self.quit(event_loop),
            (dialogs::Step::Choose(mode), dialogs::Answer::Path(path)) => {
                self.finish_project(mode, path);
                let then = self.after_save.take();
                if let Some(error) = self.ui.failure.take() {
                    let parent = self.main_parent();
                    let dialog = dialogs::error(&error, parent.as_deref());
                    self.open_dialog(event_loop, dialog);
                } else if let (FileMode::SaveScene, Some(then)) = (mode, then) {
                    self.after_saving(event_loop, then);
                }
            }
            (dialogs::Step::Choose(_), _) => self.after_save = None,
            _ => {}
        }
        self.redraw_authoring();
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        self.object_window = None;
        self.settings_window = None;
        self.tool_windows.clear();
        event_loop.exit();
    }

    /// Run a project action at the path picked in its dialog.
    fn finish_project(&mut self, mode: FileMode, path: PathBuf) {
        self.stop_play();
        let engine = self.app.engine_mut();
        let exported = crate::wasm_panels::export_data(engine);
        let mut opened = None;
        if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
            let saves = matches!(mode, FileMode::SaveScene | FileMode::SaveProjectAs);
            if let (true, Some(data)) = (saves, exported) {
                if let Err(error) = session.set_plugin_data(data) {
                    self.ui.status = format!("Ошибка данных плагинов: {error}");
                }
            }
            let generation = session.document_generation();
            session.with_scene(|session| self.ui.project_action(mode, path, session));
            if generation != session.document_generation() {
                opened = Some(session.plugin_data().clone());
            }
        }
        if let Some(data) = opened {
            if let Some(message) = crate::wasm_panels::import_data(engine, &data) {
                self.ui.status = message;
            }
        }
    }

    /// Run a request of the control channel.
    fn answer(&mut self, request: crate::control::Request) -> serde_json::Value {
        let (reply, asked) = crate::control::dispatch_to_window(self.app.engine_mut(), request);
        match asked {
            Some(asked) => crate::control::reply_with(&reply, self.window_request(asked)),
            None => reply,
        }
    }

    /// Open a scene of the project; a running game ends first.
    fn open_scene(&mut self, path: &Path) -> Result<()> {
        self.stop_play();
        let engine = self.app.engine_mut();
        let mut result = Ok(());
        if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
            let root = session.root().to_path_buf();
            result = session.open(path, &root);
            self.ui.status = match &result {
                Ok(()) => {
                    remember_project(session);
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    format!("Открыта сцена {name}")
                }
                Err(error) => format!("Ошибка открытия сцены: {error}"),
            };
            let opened = result.is_ok().then(|| session.plugin_data().clone());
            if let Err(error) = session.open_waiting_prefab() {
                self.ui.status = format!("Ошибка префаба: {error}");
            }
            if let Some(data) = opened {
                if let Some(message) = crate::wasm_panels::import_data(engine, &data) {
                    self.ui.status = message;
                }
            }
        }
        self.redraw_authoring();
        result
    }

    /// Open the scene that was asked for and is not open yet, so that the
    /// game starts in it and is not ended by it a moment later.
    fn settle_scene(&mut self) -> Result<()> {
        let services = self.app.engine_mut().services_mut();
        let Some(session) = services.get_mut::<ProjectSession>() else {
            return Ok(());
        };
        match asked_scene(session, &mut self.ui, &mut self.opening)? {
            Some(path) => self.open_scene(&path).map_err(|error| {
                Error(format!("the scene {} is not open: {error}", path.display()))
            }),
            None => Ok(()),
        }
    }

    /// Do what a command of the control channel asked of the window.
    fn window_request(&mut self, request: WindowRequest) -> Result<serde_json::Value> {
        let command = match request {
            WindowRequest::NewProject(path) => return self.control_new_project(path),
            WindowRequest::Open(path) => return self.control_open(&path),
            WindowRequest::OpenPrefab(path) => {
                self.settle_scene()?;
                let services = self.app.engine_mut().services_mut();
                let session = services
                    .get_mut::<ProjectSession>()
                    .ok_or_else(|| Error("project session unavailable".into()))?;
                session.open_prefab(&path)?;
                return Ok(serde_json::json!({"opened": true, "prefab": session.prefab_state()}));
            }
            WindowRequest::Build(run) => {
                self.settle_scene()?;
                let services = self.app.engine_mut().services_mut();
                crate::project_commands::build(services, run)?;
                return Ok(serde_json::Value::Null);
            }
            WindowRequest::Play => PlayCommand::Play,
            WindowRequest::Stop => PlayCommand::Stop,
        };
        if command == PlayCommand::Play {
            self.settle_scene()?;
        }
        let session = self
            .app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>();
        let (Some(view), Some(session)) = (&mut self.scene, session) else {
            return Err(Error("the Scene window is not ready".into()));
        };
        let playing = view.play_state() != PlayState::Stopped;
        // Play on a running game would stop it, as the button does.
        if playing != (command == PlayCommand::Play) {
            self.ui
                .play_in(view.as_mut(), session, &mut self.panels, command)?;
        }
        Ok(serde_json::json!({ "playing": command == PlayCommand::Play }))
    }

    fn control_open(&mut self, path: &Path) -> Result<serde_json::Value> {
        // What was asked for before is not wanted any more.
        self.ui.pending_open = None;
        self.ui.open_now = None;
        self.opening = None;
        self.open_scene(path)?;
        Ok(serde_json::json!({
            "opened": true,
            "scene": path.file_name().unwrap_or_default().to_string_lossy(),
        }))
    }

    fn control_new_project(&mut self, path: PathBuf) -> Result<serde_json::Value> {
        if self.dialog.is_some() {
            return Err(Error("a system dialog is open in the editor".into()));
        }
        self.finish_project(FileMode::NewProject, path);
        if let Some(error) = self.ui.failure.take() {
            return Err(Error(error));
        }
        let session = self.app.engine().services().get::<ProjectSession>();
        // Without Windows' prefix of canonical paths.
        let plain = |path: &Path| {
            let path = path.to_string_lossy();
            path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
        };
        Ok(serde_json::json!({
            "root": session.map(|session| plain(session.root())),
            "scene": session.and_then(ProjectSession::path).map(plain),
        }))
    }

    /// The main window's GPU device, shared by all other windows.
    fn gpu(&self) -> Option<GpuContext> {
        self.main_window
            .as_ref()
            .map(|main| main.surface.context().clone())
    }

    /// Stop a running game (its edits are reverted).
    fn stop_play(&mut self) {
        let Some(view) = &mut self.scene else {
            return;
        };
        if view.play_state() == PlayState::Stopped {
            return;
        }
        if let Some(session) = self
            .app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>()
        {
            let _ = view.play(session, PlayCommand::Stop);
        }
        self.panels.workspace.focus(EditorTab::Scene);
    }

    /// Re-render plugin trees for the tabs that exist now, after applying
    /// tab requests from Settings.
    fn refresh_panels(&mut self) {
        for (id, open) in self.panels.wasm.take_tab_requests() {
            let tab = EditorTab::Panel(id);
            let window = crate::wasm_panels::is_window_panel(id);
            match (open, window) {
                (true, true) => self.panels.workspace.open_window(tab),
                (true, false) => self.panels.workspace.focus(tab),
                (false, true) => {
                    self.tool_windows.remove(&tab);
                    self.panels.workspace.forget(tab);
                }
                (false, false) => self.panels.workspace.close(tab),
            }
        }
        let session = self.app.engine_mut().services_mut();
        let session = session.get_mut::<ProjectSession>();
        if session.is_some_and(ProjectSession::take_animation_request) {
            if let Some(id) = crate::wasm_panels::animation_tab() {
                self.panels.workspace.focus(EditorTab::Panel(id));
            }
        }
        let session = self.app.engine_mut().services_mut();
        let session = session.get_mut::<ProjectSession>();
        if session.is_some_and(ProjectSession::take_controller_request) {
            if let Some(id) = crate::wasm_panels::controller_tab() {
                self.panels.workspace.focus(EditorTab::Panel(id));
            }
        }
        for id in crate::wasm_panels::take_window_requests() {
            self.panels.workspace.open_window(EditorTab::Panel(id));
        }
        let tabs = self.panels.workspace.panel_tabs();
        self.panels.wasm.set_open_tabs(tabs);
        // Panels whose content changed get a few milliseconds of the frame;
        // the rest follow in the next ones.
        let budget = Duration::from_millis(3);
        if let Some(wait) = self.panels.wasm.refresh_frame(self.app.engine(), budget) {
            let when = Instant::now() + wait;
            for window in self
                .main_window
                .iter_mut()
                .chain(self.tool_windows.values_mut())
            {
                window.panels_due = Some(earliest_repaint(window.panels_due, when));
            }
        }
    }

    /// Draw one of the editor's own windows and open those it asked for.
    fn redraw(&mut self, event_loop: &ActiveEventLoop, settings: bool, object: bool) {
        let result = self.draw(settings, object);
        if let Err(error) = result {
            if object {
                self.object_catalog = None;
                self.ui.status = format!("Ошибка каталога объектов: {error}");
                if let Some(main) = &self.main_window {
                    main.want();
                }
            } else if settings {
                self.ui.settings = false;
                self.ui.status = format!("Ошибка окна настроек: {error}");
                if let Some(main) = &self.main_window {
                    main.want();
                }
            } else {
                // Whatever broke, the scene is still here to be saved.
                self.report(&error);
                if let Some(main) = &mut self.main_window {
                    main.schedule_repaint(Instant::now() + Duration::from_millis(250));
                }
            }
        }
        self.sync_settings_window(event_loop);
        self.sync_tool_windows(event_loop);
        // Do not request perpetual redraws of the catalog on its own frames.
        if !object || self.object_catalog.is_none() {
            self.sync_object_window(event_loop);
        }
    }

    fn playing(&self) -> bool {
        let view = self.scene.as_ref();
        view.is_some_and(|view| view.play_state() != PlayState::Stopped)
    }

    /// One frame of the editor: the engine and the running game once, then
    /// every window that wants it, each once.
    fn beat(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        self.advance(now);
        let session = self.app.engine_mut().services_mut();
        if let (Some(scene), Some(session)) = (&mut self.scene, session.get_mut::<ProjectSession>())
        {
            if scene.tick(session).is_err() {
                self.panels.workspace.focus(EditorTab::Console);
            }
        }
        let turn = |window: &mut Option<NativeUiWindow>| {
            window.as_mut().is_some_and(|window| window.turn.take(now))
        };
        let main = turn(&mut self.main_window);
        let settings = turn(&mut self.settings_window);
        let object = turn(&mut self.object_window);
        let tools: Vec<EditorTab> = self
            .tool_windows
            .iter_mut()
            .filter_map(|(tab, window)| window.turn.take(now).then_some(*tab))
            .collect();
        for (drawn, settings, object) in [
            (main, false, false),
            (settings, true, false),
            (object, false, true),
        ] {
            if drawn {
                self.redraw(event_loop, settings, object);
            }
        }
        for tab in tools {
            if let Err(error) = self.draw_tool(tab) {
                self.dock_tool(tab, None);
                self.ui.status = format!("Ошибка окна {}: {error}", tab.title());
            }
            self.sync_object_window(event_loop);
        }
        self.keep_moving();
        if self.scene.as_ref().is_some_and(|scene| scene.compiling()) {
            let soon = Instant::now() + Duration::from_millis(30);
            for window in self
                .main_window
                .iter_mut()
                .chain(self.tool_windows.values_mut())
            {
                window.schedule_repaint(soon);
            }
        }
    }

    /// Keep a running game's views moving and bring raised tabs forward.
    fn keep_moving(&mut self) {
        if self.playing() {
            if let Some(main) = &self.main_window {
                main.want();
            }
            for tab in [EditorTab::Scene, EditorTab::Game] {
                if let Some(window) = self.tool_windows.get(&tab) {
                    window.want();
                }
            }
        }
        if let Some(tab) = self.panels.workspace.take_raise() {
            if let Some(window) = self.tool_windows.get(&tab) {
                window.window.focus_window();
                window.want();
            }
        }
    }

    fn redraw_authoring(&self) {
        if let Some(main) = &self.main_window {
            main.want();
        }
        for window in self.tool_windows.values() {
            window.want();
        }
    }

    fn sync_tool_windows(&mut self, event_loop: &ActiveEventLoop) {
        for (tab, position) in self.panels.workspace.take_pending() {
            if self.tool_windows.contains_key(&tab) {
                continue;
            }
            // Window panels (Player Input, Build) are sized like Settings.
            let window_panel = is_window_tab(tab);
            let size = if window_panel {
                LogicalSize::new(720.0, 620.0)
            } else {
                LogicalSize::new(560.0, 480.0)
            };
            let mut attributes = Window::default_attributes()
                .with_title(tool_window_title(tab))
                .with_inner_size(size)
                .with_min_inner_size(LogicalSize::new(180.0, 120.0))
                .with_resizable(true);
            if let Some(point) =
                position.and_then(|point| desktop_point(self.main_window.as_ref()?, point))
            {
                attributes = attributes.with_position(PhysicalPosition::new(
                    point.x.saturating_sub(40),
                    point.y.saturating_sub(24),
                ));
            }
            let gpu = self.gpu();
            match NativeUiWindow::new(
                event_loop,
                &self.proxy,
                attributes,
                self.ui.dark,
                self.ui.zoom,
                gpu.as_ref(),
            ) {
                Ok(window) => {
                    self.tool_windows.insert(tab, window);
                }
                Err(error) => {
                    self.panels.workspace.attach(tab, None);
                    self.ui.status = format!("Ошибка окна {}: {error}", tab.title());
                }
            }
            self.redraw_authoring();
        }
    }

    fn dock_tool(&mut self, tab: EditorTab, point: Option<egui::Pos2>) {
        self.tool_windows.remove(&tab);
        if is_window_tab(tab) {
            // Closing a window panel closes it; it never docks.
            self.panels.workspace.forget(tab);
            self.redraw_authoring();
            return;
        }
        self.panels.workspace.attach(tab, point);
        self.redraw_authoring();
    }

    fn draw_tool(&mut self, tab: EditorTab) -> Result<()> {
        self.refresh_panels();
        let session = self
            .app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>()
            .ok_or_else(|| Error("missing authoring service".into()))?;
        let previous = session_stamp(session);
        let mut dock_back = false;
        let mut drop_at = None;
        if let Some(window) = self.tool_windows.get_mut(&tab) {
            let panels = &mut self.panels;
            let cursor = window.cursor_point();
            window.draw(self.scene.as_mut(), |ctx, canvas| {
                if !typing(ctx) {
                    crate::wasm_panels::menu_shortcuts(ctx);
                }
                let strip = !is_window_tab(tab);
                egui::TopBottomPanel::top("native_tool_tab").show_animated(ctx, strip, |ui| {
                    let response =
                        ui.add(egui::Label::new(tab.title()).sense(egui::Sense::click_and_drag()));
                    response.context_menu(|ui| {
                        if ui.button(t("Закрепить в редакторе")).clicked() {
                            dock_back = true;
                            ui.close_menu();
                        }
                    });
                    if response.drag_stopped() {
                        drop_at =
                            cursor.or_else(|| ctx.input(|input| input.pointer.interact_pos()));
                    }
                });
                egui::CentralPanel::default()
                    .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(0.0))
                    .show(ctx, |ui| {
                        panels.tool_ui(tab, ui, session, canvas);
                    });
            })?;
            window.bring_files(session);
            let point = drop_at.and_then(|point| desktop_point(window, point));
            if let Some(point) =
                point.and_then(|point| local_point(self.main_window.as_ref()?, point))
            {
                dock_back = true;
                drop_at = Some(point);
            } else {
                drop_at = None;
            }
        }
        let deleted = apply_delete_request(session, &mut self.ui);
        let requested = apply_file_requests(session, &mut self.ui);
        let changed = deleted || requested || previous != session_stamp(session);
        if let Some(path) = self.ui.open_now.take() {
            self.opening = Some(path);
            let _ = self.proxy.send_event(UiEvent::OpenScene);
        }
        if requested && (self.ui.pending_file_delete.is_some() || self.ui.pending_open.is_some()) {
            if let Some(main) = &self.main_window {
                main.window.focus_window();
            }
        }
        if deleted && self.ui.pending_delete.is_some() {
            if let Some(main) = &self.main_window {
                main.window.focus_window();
            }
        }
        if let Some(request) = session.take_add_request() {
            session.set_catalog_target(Some(request));
            self.object_catalog = Some(ObjectCatalog::new(request));
            if let Some(window) = &self.object_window {
                window.window.focus_window();
            }
        }
        let plugins_ran = self.panels.wasm.apply(self.app.engine_mut());
        if let Some(status) = self.panels.wasm.status.take() {
            self.ui.status = status;
        }
        if dock_back {
            self.dock_tool(tab, drop_at);
        } else if changed || plugins_ran {
            self.redraw_authoring();
        }
        Ok(())
    }

    fn sync_settings_window(&mut self, event_loop: &ActiveEventLoop) {
        if !self.ui.settings {
            self.settings_window = None;
            return;
        }
        if self.settings_window.is_none() {
            let gpu = self.gpu();
            let result = NativeUiWindow::new(
                event_loop,
                &self.proxy,
                Window::default_attributes()
                    .with_title(format!("AXIOM Engine — {}", t("Настройки")))
                    .with_inner_size(LogicalSize::new(900.0, 620.0))
                    .with_min_inner_size(LogicalSize::new(560.0, 360.0))
                    .with_resizable(true),
                self.ui.dark,
                self.ui.zoom,
                gpu.as_ref(),
            );
            match result {
                Ok(window) => self.settings_window = Some(window),
                Err(error) => {
                    self.ui.settings = false;
                    self.ui.status = format!("Ошибка открытия настроек: {error}");
                    if let Some(main) = &self.main_window {
                        main.want();
                    }
                }
            }
        }
    }

    fn sync_object_window(&mut self, event_loop: &ActiveEventLoop) {
        if self.object_catalog.is_none() {
            self.object_window = None;
            return;
        }
        if let Some(window) = &self.object_window {
            window.want();
            return;
        }
        let gpu = self.gpu();
        match NativeUiWindow::new(
            event_loop,
            &self.proxy,
            Window::default_attributes()
                .with_title(format!("AXIOM Engine — {}", t("Добавить объект")))
                .with_inner_size(LogicalSize::new(760.0, 520.0))
                .with_min_inner_size(LogicalSize::new(420.0, 300.0))
                .with_resizable(true),
            self.ui.dark,
            self.ui.zoom,
            gpu.as_ref(),
        ) {
            Ok(window) => self.object_window = Some(window),
            Err(error) => {
                self.object_catalog = None;
                self.ui.status = format!("Ошибка открытия каталога: {error}");
                if let Some(main) = &self.main_window {
                    main.want();
                }
            }
        }
    }

    /// The engine's part of a frame. The interface is drawn whatever a part
    /// of it makes of that.
    fn advance(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        if let Err(error) = self.app.advance(elapsed) {
            self.report(&error);
        }
    }

    /// Tell about an error of a frame, once while it stays the same.
    fn report(&mut self, error: &Error) {
        let text = format!("Ошибка: {error}");
        if self.reported.as_ref() != Some(&text) {
            eprintln!("{text}");
            self.ui.status = text.clone();
            self.reported = Some(text);
        }
    }

    fn draw(&mut self, settings: bool, object: bool) -> Result<()> {
        self.refresh_panels();
        let (session, plugins) = self
            .app
            .engine_mut()
            .services_mut()
            .get_pair_mut::<ProjectSession, PluginSettings>()
            .ok_or_else(|| Error("missing authoring services".into()))?;
        let previous = session_stamp(session);
        // However the Add Object window closed, its provider sees it.
        if self.object_catalog.is_none() && session.catalog_target().is_some() {
            session.set_catalog_target(None);
        }
        if self.ui.status != self.ui.logged_status {
            self.ui.logged_status = self.ui.status.clone();
            // The viewport logs play events itself; skip the echo.
            let echoed = session
                .console()
                .rev()
                .take(64)
                .enumerate()
                .any(|(age, entry)| {
                    // Scripts may have printed since the game started.
                    (age == 0 || entry.source == "play")
                        && entry.text.starts_with(self.ui.status.as_str())
                });
            if !self.ui.status.is_empty() && !echoed {
                let lower = self.ui.status.to_lowercase();
                let level = if lower.contains("ошибка") || lower.contains("error") {
                    crate::shell::LogLevel::Error
                } else if lower.starts_with("нельзя") {
                    crate::shell::LogLevel::Warning
                } else {
                    crate::shell::LogLevel::Info
                };
                session.log(level, "editor", self.ui.status.clone(), None, None);
            }
        }
        // Like Unity, the status bar shows the newest console line.
        if let Some(entry) = session.console().last() {
            if entry.seq != self.ui.status_seq {
                self.ui.status_seq = entry.seq;
                let line = entry.text.lines().next().unwrap_or_default();
                if !line.starts_with(self.ui.status.as_str()) || self.ui.status.is_empty() {
                    self.ui.status = line.to_owned();
                    self.ui.logged_status = self.ui.status.clone();
                }
            }
        }
        if let Some(main) = &self.main_window {
            let name = session
                .path()
                .and_then(|path| path.file_name())
                .map_or_else(
                    || t("Новая сцена"),
                    |name| name.to_string_lossy().into_owned(),
                );
            let name = match session.prefab_state() {
                Some(open) => format!("{}.aprefab", open.name),
                None => name,
            };
            let project = crate::authoring::projects::project_name(
                &crate::authoring::projects::project_folder(session.root()),
            );
            let title = format!(
                "AXIOM Engine — {project} — {name}{}",
                if session.is_dirty() { " *" } else { "" }
            );
            if title != self.title {
                main.window.set_title(&title);
                self.title = title;
            }
        }
        let appearance = (self.ui.dark, self.ui.zoom);
        let ui = &mut self.ui;
        if object {
            let mut close = false;
            if let (Some(window), Some(catalog)) =
                (&mut self.object_window, &mut self.object_catalog)
            {
                window.draw(None, |ctx, _| {
                    close |= catalog.ui(ctx, session);
                })?;
            }
            if close {
                self.object_catalog = None;
                if let Some(main) = &self.main_window {
                    main.want();
                }
            }
        } else if settings {
            if let Some(window) = &mut self.settings_window {
                let wasm = &mut self.panels.wasm;
                window.draw(None, |ctx, _| ui.settings_ui(ctx, plugins, wasm))?;
            }
        } else if let Some(window) = &mut self.main_window {
            let panels = &mut self.panels;
            window.draw(self.scene.as_mut(), |ctx, canvas| {
                ui.ui(ctx, session, canvas, panels)
            })?;
            window.bring_files(session);
            if let Some(mode) = ui.pending_dialog.take() {
                let _ = self.proxy.send_event(UiEvent::ProjectDialog(mode));
            }
            if std::mem::take(&mut ui.pending_save) {
                let _ = self.proxy.send_event(UiEvent::Save { exit: false });
            }
            if let Some(request) = session.take_add_request() {
                session.set_catalog_target(Some(request));
                self.object_catalog = Some(ObjectCatalog::new(request));
                if let Some(window) = &self.object_window {
                    window.window.focus_window();
                }
            }
        }
        let renamed = std::mem::take(&mut self.ui.redraw);
        if renamed {
            if let Some(window) = &self.settings_window {
                window
                    .window
                    .set_title(&format!("AXIOM Engine — {}", t("Настройки")));
                window.want();
            }
            for (tab, window) in &self.tool_windows {
                window.window.set_title(&tool_window_title(*tab));
            }
        }
        let deleted = apply_delete_request(session, &mut self.ui);
        let requested = apply_file_requests(session, &mut self.ui);
        if renamed || deleted || requested || previous != session_stamp(session) {
            self.redraw_authoring();
        }
        if let Some(path) = self.ui.open_now.take() {
            self.opening = Some(path);
            let _ = self.proxy.send_event(UiEvent::OpenScene);
        }
        if self.panels.wasm.apply(self.app.engine_mut()) {
            if let Some(main) = &self.main_window {
                main.want();
            }
        }
        // The built-in agent's replies are applied here, on the UI frame.
        if crate::system_agent::pump(self.app.engine_mut().services_mut()) {
            if let Some(main) = &self.main_window {
                main.want();
            }
        }
        if let Some(status) = self.panels.wasm.status.take() {
            self.ui.status = status;
        }
        if appearance != (self.ui.dark, self.ui.zoom) {
            for window in [
                &self.main_window,
                &self.settings_window,
                &self.object_window,
            ]
            .into_iter()
            .flatten()
            {
                window.apply_appearance(self.ui.dark, self.ui.zoom);
            }
            for window in self.tool_windows.values() {
                window.apply_appearance(self.ui.dark, self.ui.zoom);
            }
        }
        Ok(())
    }
}

impl ApplicationHandler<UiEvent> for Desktop<'_> {
    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        // Movement of a locked cursor (the Game tab of a playing game).
        if let winit::event::DeviceEvent::MouseMotion { delta } = event {
            for window in self
                .main_window
                .iter_mut()
                .chain(self.tool_windows.values_mut())
            {
                window.input.on_mouse_motion(delta);
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UiEvent) {
        match event {
            UiEvent::Control => {
                if let Some(control) = self.control.take() {
                    if control.service(|request| self.answer(request)) {
                        self.redraw_authoring();
                    }
                    self.control = Some(control);
                }
            }
            UiEvent::ProjectDialog(mode) => self.project_dialog(event_loop, mode),
            UiEvent::Dialog => self.poll_dialog(event_loop),
            UiEvent::Save { exit } => {
                if exit {
                    self.save_then(event_loop, AfterSave::Exit);
                } else if let Saved::NeedsName = self.save_scene() {
                    self.project_dialog(event_loop, FileMode::SaveScene);
                }
                self.redraw_authoring();
            }
            UiEvent::OpenScene => {
                if let Some(path) = self.opening.take() {
                    // The status bar tells of an error.
                    let _ = self.open_scene(&path);
                }
            }
            UiEvent::Repaint(id, when) => {
                if let Some(window) = self
                    .tool_windows
                    .values_mut()
                    .find(|window| window.window.id() == id)
                {
                    window.schedule_repaint(when);
                    return;
                }
                for window in [
                    &mut self.main_window,
                    &mut self.settings_window,
                    &mut self.object_window,
                ]
                .into_iter()
                .flatten()
                {
                    if window.window.id() == id {
                        window.schedule_repaint(when);
                        break;
                    }
                }
            }
            UiEvent::Wake(id) => {
                if let Some(window) = self
                    .tool_windows
                    .values()
                    .find(|window| window.window.id() == id)
                {
                    window.want();
                    return;
                }
                for window in [
                    &self.main_window,
                    &self.settings_window,
                    &self.object_window,
                ]
                .into_iter()
                .flatten()
                {
                    if window.window.id() == id {
                        window.want();
                        break;
                    }
                }
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.main_window.is_some() {
            return;
        }
        match NativeUiWindow::new(
            event_loop,
            &self.proxy,
            Window::default_attributes()
                .with_title("AXIOM Engine")
                .with_inner_size(LogicalSize::new(1200.0, 800.0))
                .with_min_inner_size(LogicalSize::new(640.0, 400.0)),
            self.ui.dark,
            self.ui.zoom,
            None,
        ) {
            Ok(window) => {
                crate::branding::dock();
                // The Scene/Game provider renders on the main window's device.
                if let Some(driver) = self.app.engine().services().get::<SceneDriver>().copied() {
                    match (driver.create)(window.surface.context(), window.surface.format()) {
                        Ok(view) => self.scene = Some(view),
                        Err(error) => {
                            self.ui.status = format!("Окно «Сцена» недоступно: {error}");
                        }
                    }
                }
                self.main_window = Some(window);
                self.last = Instant::now();
                self.sync_settings_window(event_loop);
                self.sync_object_window(event_loop);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        let tabs = std::mem::take(&mut self.tool_windows).into_keys();
        let pending = self
            .panels
            .workspace
            .take_pending()
            .into_iter()
            .map(|(tab, _)| tab);
        for tab in tabs.chain(pending).collect::<Vec<_>>() {
            if is_window_tab(tab) {
                self.panels.workspace.forget(tab);
            } else {
                self.panels.workspace.attach(tab, None);
            }
        }
        self.object_window = None;
        self.settings_window = None;
        self.scene = None;
        self.main_window = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let tool = self
            .tool_windows
            .iter()
            .find_map(|(tab, window)| (window.window.id() == id).then_some(*tab));
        if let Some(tab) = tool {
            if matches!(event, WindowEvent::CloseRequested) {
                self.dock_tool(tab, None);
                return;
            }
            if let Some(window) = self.tool_windows.get_mut(&tab) {
                window.process_event(&event);
            }
            if matches!(event, WindowEvent::RedrawRequested) {
                if let Some(window) = self.tool_windows.get(&tab) {
                    window.turn.wanted.set(true);
                }
                self.beat(event_loop);
            }
            return;
        }
        let settings = self
            .settings_window
            .as_ref()
            .is_some_and(|window| window.window.id() == id);
        let main = self
            .main_window
            .as_ref()
            .is_some_and(|window| window.window.id() == id);
        let object = self
            .object_window
            .as_ref()
            .is_some_and(|window| window.window.id() == id);
        if !settings && !main && !object {
            return;
        }
        if matches!(event, WindowEvent::CloseRequested) {
            if object {
                self.object_catalog = None;
                self.object_window = None;
            } else if settings {
                self.ui.settings = false;
                self.settings_window = None;
            } else {
                self.stop_play();
                let dirty = self
                    .app
                    .engine()
                    .services()
                    .get::<ProjectSession>()
                    .is_some_and(ProjectSession::is_dirty);
                if self.dialog.is_some() {
                    // A system dialog is waiting; it is answered first.
                    return;
                }
                if dirty {
                    // A system dialog owned by the editor window; the editor
                    // keeps running until it is answered.
                    let parent = self.main_parent();
                    let scene = self.scene_name();
                    let dialog = dialogs::save_before_exit(&scene, parent.as_deref());
                    self.open_dialog(event_loop, dialog);
                    return;
                }
                self.quit(event_loop);
            }
            return;
        }
        let window = if object {
            self.object_window.as_mut()
        } else if settings {
            self.settings_window.as_mut()
        } else {
            self.main_window.as_mut()
        };
        if let Some(window) = window {
            window.process_event(&event);
            if main
                && matches!(
                    event,
                    WindowEvent::MouseInput {
                        state: ElementState::Released,
                        button: MouseButton::Left,
                        ..
                    }
                )
            {
                if let Some(point) = window.cursor_point() {
                    self.panels.workspace.note_release(point);
                }
                window.want();
            }
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            let window = if object {
                &self.object_window
            } else if settings {
                &self.settings_window
            } else {
                &self.main_window
            };
            if let Some(window) = window {
                window.turn.wanted.set(true);
            }
            self.beat(event_loop);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Nothing may be there to draw: windows are minimized or rest.
        if self.playing() && self.last.elapsed() >= LONGEST_BEAT {
            self.beat(event_loop);
        }
        let now = Instant::now();
        let beat = self.playing().then(|| self.last + LONGEST_BEAT);
        let next = [
            &mut self.main_window,
            &mut self.settings_window,
            &mut self.object_window,
        ]
        .into_iter()
        .flatten()
        .chain(self.tool_windows.values_mut())
        .filter_map(|window| window.repaint_deadline(now, &self.proxy))
        .chain(beat)
        .min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window that always wants a frame leaves the others theirs, and one
    /// whose screen takes none holds them up once in a while only.
    #[test]
    fn every_window_gets_its_turn() {
        let start = Instant::now();
        let mut windows = [(); 3].map(|()| FrameTurn::wanted());
        let mut drawn = [0; 3];
        let mut now = start;
        while now < start + Duration::from_secs(9) {
            now += Duration::from_millis(16);
            for (index, window) in windows.iter_mut().enumerate() {
                if window.take(now) {
                    drawn[index] += 1;
                    let stalled = index == 2;
                    let waited = Duration::from_millis(if stalled { 1000 } else { 1 });
                    now += waited;
                    window.waited(now, waited);
                    window.wanted.set(true);
                }
            }
        }
        assert_eq!(drawn[0], drawn[1]);
        assert!(drawn[0] > 300, "{drawn:?}");
        assert!((2..=3).contains(&drawn[2]), "{drawn:?}");
        // What nobody wants is not drawn, a resting one is not forgotten.
        let mut idle = FrameTurn::default();
        assert!(!idle.take(now));
        assert!(windows[2].due().is_some() && windows[0].due().is_none());
    }

    /// A game that starts before its scene is open would be ended by it.
    #[test]
    fn a_game_waits_for_the_scene_that_was_asked_for() {
        let root = std::env::temp_dir().join(format!("axiom-asked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("Main.ascene"), "{}").unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let (mut menu, mut opening) = (Menu::default(), None);
        assert_eq!(asked_scene(&mut session, &mut menu, &mut opening), Ok(None));
        // Not seen by the window yet, and seen by it already.
        session.request_open("Main.ascene", false).unwrap();
        let found = asked_scene(&mut session, &mut menu, &mut opening).unwrap();
        assert!(found.unwrap().ends_with("Main.ascene"));
        opening = Some(root.join("Main.ascene"));
        let found = asked_scene(&mut session, &mut menu, &mut opening).unwrap();
        assert!(found.is_some() && opening.is_none(), "once");
        // The changes of the open scene are not lost for it.
        session.request_add_object(None);
        let request = session.take_add_request().unwrap();
        session
            .add_object(request, crate::object_catalog::ObjectType::Empty)
            .unwrap();
        session.request_open("Main.ascene", false).unwrap();
        let error = asked_scene(&mut session, &mut menu, &mut opening).unwrap_err();
        assert!(error.0.contains("answer it first"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn later_repaint_requests_do_not_postpone_pending_frames() {
        let now = Instant::now();
        let later = now + Duration::from_millis(100);
        assert_eq!(earliest_repaint(None, later), later);
        assert_eq!(earliest_repaint(Some(now), later), now);
        assert_eq!(earliest_repaint(Some(later), now), now);
    }

    #[test]
    fn scene_extension_is_normalized_without_losing_filename() {
        for (input, expected) in [
            ("project", "project.ascene"),
            ("project.ascene", "project.ascene"),
            ("project.ASCENE", "project.ASCENE"),
            ("project.axiom.json", "project.ascene"),
            ("project.v2", "project.v2.ascene"),
            ("folder/Моя сцена", "folder/Моя сцена.ascene"),
        ] {
            assert_eq!(scene_save_path(Path::new(input)), PathBuf::from(expected));
        }
    }

    #[test]
    fn selected_ui_has_the_expected_role_and_requirements() {
        let info = provider().unwrap().info();
        assert_eq!(info.role, UI_ROLE);
        assert_eq!(info.revision, UI_REVISION);
        assert_eq!(info.requires, UI_REQUIREMENTS);
        assert_eq!(GITHUB, "https://github.com/IceRain3/axiom");
    }
}
