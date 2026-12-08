//! First replaceable system plugin: native window, menu and dialogs.
use crate::object_catalog::ObjectCatalog;
use crate::plugins::PluginSettings;
use crate::shell::{ProjectSession, UiDriver, PROJECT_ROLE, UI_REQUIREMENTS, UI_REVISION, UI_ROLE};
use crate::system_builder::{BuildJob, BuilderDriver, BUILDER_ROLE};
use crate::system_explorer::{ExplorerDriver, ExplorerView, EXPLORER_ROLE};
use crate::system_hierarchy::{HierarchyDriver, HierarchyView, HIERARCHY_ROLE};
use crate::system_inspector::{InspectorDriver, InspectorView, INSPECTOR_ROLE};
use crate::system_scene::{Overlay, SceneDriver, SceneView, SCENE_ROLE};
use axiom_core::{Application, Error, Plugin, PluginContext, Provider, Result};
use axiom_render::gpu::WindowSurface;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowAttributes, WindowId},
};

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
    Provider::new(SystemUi, UI_REVISION, "system_ui", 8, UI_REQUIREMENTS)
}

fn run(app: &mut Application) -> Result<()> {
    let event_loop = EventLoop::new().map_err(|error| Error(error.to_string()))?;
    let hierarchy = app
        .engine()
        .services()
        .get::<HierarchyDriver>()
        .map(|driver| (driver.create)());
    let inspector = app
        .engine()
        .services()
        .get::<InspectorDriver>()
        .map(|driver| (driver.create)());
    let explorer = app
        .engine()
        .services()
        .get::<ExplorerDriver>()
        .map(|driver| (driver.create)());
    let builder = app.engine().services().get::<BuilderDriver>().copied();
    let mut desktop = Desktop {
        app,
        builder,
        ui: Menu::default(),
        panels: Panels {
            hierarchy,
            inspector,
            explorer,
        },
        main_window: None,
        settings_window: None,
        object_window: None,
        object_catalog: None,
        last: Instant::now(),
        error: None,
    };
    event_loop
        .run_app(&mut desktop)
        .map_err(|error| Error(error.to_string()))?;
    desktop.error.map_or(Ok(()), Err)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileMode {
    Open,
    Save,
}

struct FileDialog {
    mode: FileMode,
    path: String,
    root: String,
    directory: PathBuf,
    entries: Vec<(PathBuf, bool)>,
    warning: String,
}

impl FileDialog {
    fn new(mode: FileMode, session: &ProjectSession) -> Self {
        let directory = session
            .path()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| session.root().to_path_buf());
        let path = if mode == FileMode::Save {
            directory.join("project.axiom.json").display().to_string()
        } else {
            String::new()
        };
        let mut dialog = Self {
            mode,
            path,
            root: session.root().display().to_string(),
            directory,
            entries: Vec::new(),
            warning: String::new(),
        };
        dialog.refresh();
        dialog
    }

    fn refresh(&mut self) {
        self.entries.clear();
        self.warning.clear();
        match std::fs::read_dir(&self.directory) {
            Ok(entries) => {
                for (index, entry) in entries.enumerate() {
                    if index >= 512 {
                        self.warning =
                            "Показаны первые 512 записей. Можно ввести путь вручную.".into();
                        break;
                    }
                    if let Ok(entry) = entry {
                        let path = entry.path();
                        if let Ok(kind) = entry.file_type() {
                            if kind.is_dir()
                                || (kind.is_file()
                                    && path
                                        .extension()
                                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json")))
                            {
                                self.entries.push((path, kind.is_dir()));
                            }
                        }
                    }
                }
                self.entries
                    .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            }
            Err(error) => self.warning = error.to_string(),
        }
    }

    fn navigate(&mut self, path: PathBuf) {
        self.directory = path;
        self.refresh();
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    #[default]
    General,
    Plugins,
}

struct Menu {
    build_job: Option<BuildJob>,
    file: Option<FileDialog>,
    settings: bool,
    settings_page: SettingsPage,
    plugin_error: String,
    dark: bool,
    zoom: f32,
    status: String,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            build_job: None,
            file: None,
            settings: false,
            settings_page: SettingsPage::General,
            plugin_error: String::new(),
            dark: true,
            zoom: 1.0,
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
    fn ui(
        &mut self,
        ctx: &egui::Context,
        session: &mut ProjectSession,
        canvas: &mut Canvas,
        panels: &mut Panels,
        builder: Option<BuilderDriver>,
    ) {
        if let Some(job) = &self.build_job {
            match job.result.try_recv() {
                Ok(result) => {
                    self.status = match result {
                        Ok(path) => format!("Сборка готова: {}", path.display()),
                        Err(error) => format!("Ошибка сборки: {error}"),
                    };
                    self.build_job = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.status = "Сборка прервана".into();
                    self.build_job = None;
                }
            }
        }
        egui::TopBottomPanel::top("main_menu").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Файл", |ui| {
                    if ui.button("Открыть проект").clicked() {
                        self.file = Some(FileDialog::new(FileMode::Open, session));
                        ui.close_menu();
                    }
                    if ui.button("Сохранить проект").clicked() {
                        self.file = Some(FileDialog::new(FileMode::Save, session));
                        ui.close_menu();
                    }
                    if ui
                        .add_enabled(
                            builder.is_some() && self.build_job.is_none(),
                            egui::Button::new("Собрать проект"),
                        )
                        .clicked()
                    {
                        if let Some(driver) = builder {
                            match (driver.start)(session) {
                                Ok(job) => {
                                    self.build_job = Some(job);
                                    self.status = "Сборка проекта...".into();
                                    ctx.request_repaint_after(Duration::from_millis(100));
                                }
                                Err(error) => self.status = format!("Ошибка сборки: {error}"),
                            }
                        }
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button("Настройки").clicked() {
                        self.settings = true;
                        ui.close_menu();
                    }
                });
                ui.menu_button("О программе", |ui| {
                    ui.label(concat!("AXIOM Engine ", env!("CARGO_PKG_VERSION")));
                    if ui.link(GITHUB).clicked() {
                        if let Err(error) = open_github() {
                            self.status = format!("Ошибка: {error}");
                        }
                        ui.close_menu();
                    }
                });
            });
        });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    session
                        .path()
                        .map_or_else(|| "Новый проект".into(), |path| path.display().to_string()),
                );
                ui.separator();
                ui.label(&self.status);
            });
        });
        if let Some(inspector) = &mut panels.inspector {
            inspector.ui(ctx, session);
        }
        if let Some(explorer) = &mut panels.explorer {
            explorer.ui(ctx, session);
        }
        if let Some(hierarchy) = &mut panels.hierarchy {
            hierarchy.ui(ctx, session);
        }
        let frame = if matches!(canvas, Canvas::Scene(_)) {
            egui::Frame::NONE.inner_margin(6.0)
        } else {
            egui::Frame::central_panel(&ctx.style())
        };
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if let Canvas::Scene(view) = canvas {
                view.ui(ui, session);
            } else {
                ui.label("Scene View недоступен. Настройки и проекты остаются доступны.");
            }
        });
        self.file_dialog(ctx, session);
    }

    /// The settings window has its own native surface and egui context.
    /// Panels use the available client area rather than a fixed inner dialog.
    fn settings_ui(&mut self, ctx: &egui::Context, plugins: &mut PluginSettings) {
        egui::TopBottomPanel::bottom("settings_footer").show(ctx, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Закрыть").clicked() {
                    self.settings = false;
                }
            });
        });
        egui::SidePanel::left("settings_navigation")
            .resizable(false)
            .exact_width(164.0)
            .show(ctx, |ui| {
                ui.heading("Настройки");
                ui.add_space(12.0);
                ui.selectable_value(&mut self.settings_page, SettingsPage::General, "Общие");
                ui.selectable_value(&mut self.settings_page, SettingsPage::Plugins, "Плагины");
            });
        egui::CentralPanel::default().show(ctx, |ui| match self.settings_page {
            SettingsPage::General => {
                ui.heading("Общие");
                ui.add_space(8.0);
                if ui.checkbox(&mut self.dark, "Тёмная тема").changed() {
                    ctx.set_visuals(if self.dark {
                        egui::Visuals::dark()
                    } else {
                        egui::Visuals::light()
                    });
                }
                if ui
                    .add(egui::Slider::new(&mut self.zoom, 0.8..=1.5).text("Масштаб интерфейса"))
                    .changed()
                {
                    ctx.set_zoom_factor(self.zoom);
                }
                ui.label("Тема и масштаб действуют до закрытия приложения.");
            }
            SettingsPage::Plugins => self.plugin_page(ui, plugins),
        });
    }

    fn plugin_page(&mut self, ui: &mut egui::Ui, plugins: &mut PluginSettings) {
        ui.heading("Плагины");
        ui.label("Системные плагины обязательны и всегда включены.");
        if plugins.restart_required() {
            ui.label("Перезапустите AXIOM, чтобы применить изменения.");
        }
        if !self.plugin_error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.plugin_error);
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
                                        UI_ROLE => "UI",
                                        PROJECT_ROLE => "Служба проекта",
                                        SCENE_ROLE => "Scene View",
                                        HIERARCHY_ROLE => "Hierarchy",
                                        INSPECTOR_ROLE => "Inspector",
                                        EXPLORER_ROLE => "Project Explorer",
                                        BUILDER_ROLE => "Builder",
                                        role => role,
                                    };
                                    ui.strong(name);
                                    ui.small(format!(
                                        "{} · v{} · API {}",
                                        entry.info.implementation,
                                        entry.info.implementation_version,
                                        entry.info.revision
                                    ));
                                    ui.small(if entry.system {
                                        "Системный · всегда включён"
                                    } else if entry.active != entry.enabled {
                                        "Изменение после перезапуска"
                                    } else if entry.active {
                                        "Пользовательский · активен"
                                    } else {
                                        "Пользовательский · отключён"
                                    });
                                },
                            );
                            let mut enabled = entry.enabled;
                            let response = ui
                                .add_enabled_ui(!entry.system, |ui| toggle(ui, &mut enabled))
                                .inner;
                            if response.changed() {
                                change = Some((entry.info.role, enabled));
                            }
                            ui.small(if enabled { "Вкл" } else { "Выкл" });
                        });
                        ui.add_space(4.0);
                        ui.separator();
                    });
                }
                if plugins.entries().iter().all(|entry| entry.system) {
                    ui.small("Дополнительные плагины не подключены.");
                }
            });
        if let Some((role, enabled)) = change {
            self.plugin_error = match plugins.set_enabled(role, enabled) {
                Ok(()) => String::new(),
                Err(error) => format!("Не удалось изменить состояние: {error}"),
            };
            ui.ctx().request_repaint();
        }
    }

    fn file_dialog(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        let Some(dialog) = &mut self.file else {
            return;
        };
        let mut open = true;
        let mut done = false;
        let mut navigate = None;
        let title = if dialog.mode == FileMode::Open {
            "Открыть проект"
        } else {
            "Сохранить проект"
        };
        egui::Window::new(title)
            .id(egui::Id::new("project_file_dialog"))
            .open(&mut open)
            .collapsible(false)
            .default_width(540.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Вверх").clicked() {
                        navigate = dialog.directory.parent().map(Path::to_path_buf);
                    }
                    if ui.button("Обновить").clicked() {
                        dialog.refresh();
                    }
                    ui.label(dialog.directory.display().to_string());
                });
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (path, directory) in &dialog.entries {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            let label = if *directory {
                                format!("[{name}]")
                            } else {
                                name.into_owned()
                            };
                            if ui.selectable_label(false, label).clicked() {
                                if *directory {
                                    navigate = Some(path.clone());
                                } else {
                                    dialog.path = path.display().to_string();
                                }
                            }
                        }
                    });
                if !dialog.warning.is_empty() {
                    ui.label(&dialog.warning);
                }
                ui.label("Путь к проекту (.axiom.json)");
                ui.add(egui::TextEdit::singleline(&mut dialog.path).desired_width(f32::INFINITY));
                if dialog.mode == FileMode::Open {
                    ui.label("Корневая папка ресурсов");
                    ui.add(
                        egui::TextEdit::singleline(&mut dialog.root).desired_width(f32::INFINITY),
                    );
                } else {
                    ui.label("Сохранение в новый файл. Существующие файлы не перезаписываются.");
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!dialog.path.trim().is_empty(), egui::Button::new(title))
                        .clicked()
                    {
                        let path = PathBuf::from(dialog.path.trim());
                        let path = if path.is_absolute() {
                            path
                        } else {
                            dialog.directory.join(path)
                        };
                        let result = if dialog.mode == FileMode::Open {
                            session.open(&path, Path::new(dialog.root.trim()))
                        } else {
                            session.save_new(&path)
                        };
                        match result {
                            Ok(()) => {
                                self.status = if dialog.mode == FileMode::Open {
                                    "Проект открыт".into()
                                } else {
                                    "Проект сохранён".into()
                                };
                                done = true;
                            }
                            Err(error) => dialog.warning = format!("Ошибка: {error}"),
                        }
                    }
                    if ui.button("Отмена").clicked() {
                        done = true;
                    }
                });
            });
        if let Some(path) = navigate {
            dialog.navigate(path);
        }
        if done || !open {
            self.file = None;
        }
    }
}

/// A real on/off switch; disabled controls do not mutate their value.
fn toggle(ui: &mut egui::Ui, enabled: &mut bool) -> egui::Response {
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

enum Canvas {
    Plain(WindowSurface),
    Scene(Box<dyn SceneView>),
}

impl Canvas {
    fn device(&self) -> &wgpu::Device {
        match self {
            Self::Plain(surface) => surface.device(),
            Self::Scene(view) => view.device(),
        }
    }
    fn queue(&self) -> &wgpu::Queue {
        match self {
            Self::Plain(surface) => surface.queue(),
            Self::Scene(view) => view.queue(),
        }
    }
    fn format(&self) -> wgpu::TextureFormat {
        match self {
            Self::Plain(surface) => surface.format(),
            Self::Scene(view) => view.format(),
        }
    }
    fn size(&self) -> [u32; 2] {
        match self {
            Self::Plain(surface) => surface.size(),
            Self::Scene(view) => view.size(),
        }
    }
    fn resize(&mut self, width: u32, height: u32) {
        match self {
            Self::Plain(surface) => surface.resize(width, height),
            Self::Scene(view) => view.resize(width, height),
        }
    }
    fn render(&mut self, pixels_per_point: f32, overlay: &mut Overlay<'_>) -> Result<bool> {
        match self {
            Self::Plain(surface) => surface.paint(|device, queue, encoder, view| {
                overlay(device, queue, encoder, view);
                Ok(())
            }),
            Self::Scene(view) => view.render(pixels_per_point, overlay),
        }
    }
}

/// Independent top-level OS window. Each surface has its own painter, input
/// and repaint deadline. The authoring services remain shared by the host.
struct NativeUiWindow {
    painter: egui_wgpu::Renderer,
    canvas: Canvas,
    input: egui_winit::State,
    context: egui::Context,
    window: Arc<Window>,
    repaint: Option<Instant>,
}

impl NativeUiWindow {
    fn new(
        event_loop: &ActiveEventLoop,
        attributes: WindowAttributes,
        dark: bool,
        zoom: f32,
        scene: Option<SceneDriver>,
    ) -> Result<Self> {
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .map_err(|error| Error(error.to_string()))?,
        );
        let canvas = if let Some(driver) = scene {
            match (driver.create)(window.clone()) {
                Ok(view) => Canvas::Scene(view),
                Err(error) => {
                    eprintln!("Scene View unavailable: {error}");
                    Canvas::Plain(pollster::block_on(WindowSurface::new(window.clone()))?)
                }
            }
        } else {
            Canvas::Plain(pollster::block_on(WindowSurface::new(window.clone()))?)
        };
        let context = egui::Context::default();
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
        let painter = egui_wgpu::Renderer::new(canvas.device(), canvas.format(), None, 1, false);
        window.request_redraw();
        Ok(Self {
            painter,
            canvas,
            input,
            context,
            window,
            repaint: None,
        })
    }

    fn apply_appearance(&self, dark: bool, zoom: f32) {
        self.context.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
        self.context.set_zoom_factor(zoom);
        self.window.request_redraw();
    }

    fn draw(&mut self, mut ui: impl FnMut(&egui::Context, &mut Canvas)) -> Result<()> {
        let window = &self.window;
        if window.inner_size().width == 0 || window.inner_size().height == 0 {
            self.repaint = None;
            return Ok(());
        }
        let input = &mut self.input;
        let painter = &mut self.painter;
        let canvas = &mut self.canvas;
        let context = &self.context;
        let output = context.run(input.take_egui_input(window), |ctx| ui(ctx, canvas));
        input.handle_platform_output(window, output.platform_output);
        let repaint = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
        let jobs = context.tessellate(output.shapes, output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: canvas.size(),
            pixels_per_point: output.pixels_per_point,
        };
        // Apply texture updates before acquiring the surface, even on a skipped
        // frame. The next frame can reuse the same font atlas.
        for (id, delta) in &output.textures_delta.set {
            painter.update_texture(canvas.device(), canvas.queue(), *id, delta);
        }
        let scene = matches!(canvas, Canvas::Scene(_));
        let presented = canvas.render(
            output.pixels_per_point,
            &mut |device, queue, encoder, view| {
                let extra = painter.update_buffers(device, queue, encoder, &jobs, &screen);
                queue.submit(extra);
                let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("AXIOM system UI"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if scene {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                painter.render(&mut pass.forget_lifetime(), &jobs, &screen);
            },
        )?;
        for id in &output.textures_delta.free {
            painter.free_texture(id);
        }
        self.repaint = if presented {
            repaint
        } else {
            Some(Instant::now() + Duration::from_millis(32))
        };
        Ok(())
    }

    fn process_event(&mut self, event: &WindowEvent) {
        let response = self.input.on_window_event(&self.window, event);
        if matches!(
            event,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            let size = self.window.inner_size();
            self.canvas.resize(size.width, size.height);
            self.window.request_redraw();
        } else if response.repaint {
            self.window.request_redraw();
        }
    }

    fn repaint_deadline(&mut self, now: Instant) -> Option<Instant> {
        if self.repaint.is_some_and(|time| time <= now) {
            self.repaint = None;
            self.window.request_redraw();
        }
        self.repaint
    }
}

struct Panels {
    hierarchy: Option<Box<dyn HierarchyView>>,
    inspector: Option<Box<dyn InspectorView>>,
    explorer: Option<Box<dyn ExplorerView>>,
}

struct Desktop<'a> {
    app: &'a mut Application,
    builder: Option<BuilderDriver>,
    ui: Menu,
    panels: Panels,
    main_window: Option<NativeUiWindow>,
    settings_window: Option<NativeUiWindow>,
    object_window: Option<NativeUiWindow>,
    object_catalog: Option<ObjectCatalog>,
    last: Instant,
    error: Option<Error>,
}

impl Desktop<'_> {
    fn sync_settings_window(&mut self, event_loop: &ActiveEventLoop) {
        if !self.ui.settings {
            self.settings_window = None;
            return;
        }
        if self.settings_window.is_none() {
            let result = NativeUiWindow::new(
                event_loop,
                Window::default_attributes()
                    .with_title("AXIOM Engine — Настройки")
                    .with_inner_size(LogicalSize::new(900.0, 620.0))
                    .with_min_inner_size(LogicalSize::new(560.0, 360.0))
                    .with_resizable(true),
                self.ui.dark,
                self.ui.zoom,
                None,
            );
            match result {
                Ok(window) => self.settings_window = Some(window),
                Err(error) => {
                    self.ui.settings = false;
                    self.ui.status = format!("Ошибка открытия настроек: {error}");
                    if let Some(main) = &self.main_window {
                        main.window.request_redraw();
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
            window.window.request_redraw();
            return;
        }
        match NativeUiWindow::new(
            event_loop,
            Window::default_attributes()
                .with_title("AXIOM Engine — Добавить объект")
                .with_inner_size(LogicalSize::new(760.0, 520.0))
                .with_min_inner_size(LogicalSize::new(420.0, 300.0))
                .with_resizable(true),
            self.ui.dark,
            self.ui.zoom,
            None,
        ) {
            Ok(window) => self.object_window = Some(window),
            Err(error) => {
                self.object_catalog = None;
                self.ui.status = format!("Ошибка открытия каталога: {error}");
                if let Some(main) = &self.main_window {
                    main.window.request_redraw();
                }
            }
        }
    }

    fn draw(&mut self, settings: bool, object: bool) -> Result<()> {
        let now = Instant::now();
        self.app
            .advance(now.duration_since(self.last).as_secs_f64())?;
        self.last = now;
        let (session, plugins) = self
            .app
            .engine_mut()
            .services_mut()
            .get_pair_mut::<ProjectSession, PluginSettings>()
            .ok_or_else(|| Error("missing authoring services".into()))?;
        let appearance = (self.ui.dark, self.ui.zoom);
        let ui = &mut self.ui;
        if object {
            let mut close = false;
            if let (Some(window), Some(catalog)) =
                (&mut self.object_window, &mut self.object_catalog)
            {
                window.draw(|ctx, _| {
                    close |= catalog.ui(ctx, session);
                })?;
            }
            if close {
                self.object_catalog = None;
                if let Some(main) = &self.main_window {
                    main.window.request_redraw();
                }
            }
        } else if settings {
            if let Some(window) = &mut self.settings_window {
                window.draw(|ctx, _| ui.settings_ui(ctx, plugins))?;
            }
        } else if let Some(window) = &mut self.main_window {
            let panels = &mut self.panels;
            let builder = self.builder;
            window.draw(|ctx, canvas| ui.ui(ctx, session, canvas, panels, builder))?;
            if let Some(request) = session.take_add_request() {
                self.object_catalog = Some(ObjectCatalog::new(request));
                if let Some(window) = &self.object_window {
                    window.window.focus_window();
                }
            }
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
        }
        Ok(())
    }
}

impl ApplicationHandler for Desktop<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.main_window.is_some() {
            return;
        }
        match NativeUiWindow::new(
            event_loop,
            Window::default_attributes()
                .with_title("AXIOM Engine")
                .with_inner_size(LogicalSize::new(1200.0, 800.0))
                .with_min_inner_size(LogicalSize::new(640.0, 400.0)),
            self.ui.dark,
            self.ui.zoom,
            self.app.engine().services().get::<SceneDriver>().copied(),
        ) {
            Ok(window) => {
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
        self.object_window = None;
        self.settings_window = None;
        self.main_window = None;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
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
                self.object_window = None;
                self.settings_window = None;
                event_loop.exit();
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
        }
        if matches!(event, WindowEvent::RedrawRequested) {
            if let Err(error) = self.draw(settings, object) {
                if object {
                    self.object_catalog = None;
                    self.ui.status = format!("Ошибка каталога объектов: {error}");
                    if let Some(main) = &self.main_window {
                        main.window.request_redraw();
                    }
                } else if settings {
                    self.ui.settings = false;
                    self.ui.status = format!("Ошибка окна настроек: {error}");
                    if let Some(main) = &self.main_window {
                        main.window.request_redraw();
                    }
                } else {
                    self.error = Some(error);
                    event_loop.exit();
                    return;
                }
            }
            self.sync_settings_window(event_loop);
            // Do not request perpetual redraws of the catalog on its own frames.
            if !object || self.object_catalog.is_none() {
                self.sync_object_window(event_loop);
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let next = [
            &mut self.main_window,
            &mut self.settings_window,
            &mut self.object_window,
        ]
        .into_iter()
        .flatten()
        .filter_map(|window| window.repaint_deadline(now))
        .min();
        event_loop.set_control_flow(next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_ui_has_the_expected_role_and_requirements() {
        let info = provider().unwrap().info();
        assert_eq!(info.role, UI_ROLE);
        assert_eq!(info.revision, UI_REVISION);
        assert_eq!(info.requires, UI_REQUIREMENTS);
        assert_eq!(GITHUB, "https://github.com/IceRain3/axiom");
    }
}
