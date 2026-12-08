//! First replaceable system plugin: native window, menu and dialogs.
use crate::shell::{ProjectSession, UiDriver, PROJECT_ROLE, UI_REQUIREMENTS, UI_REVISION, UI_ROLE};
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
    window::{Window, WindowId},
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
    Provider::new(SystemUi, UI_REVISION, "system_ui", 1, UI_REQUIREMENTS)
}

fn run(app: &mut Application) -> Result<()> {
    let event_loop = EventLoop::new().map_err(|error| Error(error.to_string()))?;
    let mut desktop = Desktop {
        app,
        context: egui::Context::default(),
        ui: Menu::default(),
        window: None,
        input: None,
        surface: None,
        painter: None,
        last: Instant::now(),
        repaint: None,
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

struct Menu {
    file: Option<FileDialog>,
    settings: bool,
    dark: bool,
    zoom: f32,
    status: String,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            file: None,
            settings: false,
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
    fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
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
        egui::CentralPanel::default().show(ctx, |_| {});
        self.file_dialog(ctx, session);
        if self.settings {
            let mut open = self.settings;
            let mut close = false;
            egui::Window::new("Настройки")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    if ui.checkbox(&mut self.dark, "Тёмная тема").changed() {
                        ctx.set_visuals(if self.dark {
                            egui::Visuals::dark()
                        } else {
                            egui::Visuals::light()
                        });
                    }
                    if ui
                        .add(
                            egui::Slider::new(&mut self.zoom, 0.8..=1.5).text("Масштаб интерфейса"),
                        )
                        .changed()
                    {
                        ctx.set_zoom_factor(self.zoom);
                    }
                    ui.label("Настройки действуют до закрытия приложения.");
                    close = ui.button("Закрыть").clicked();
                });
            self.settings = open && !close;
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

struct Desktop<'a> {
    app: &'a mut Application,
    context: egui::Context,
    ui: Menu,
    window: Option<Arc<Window>>,
    input: Option<egui_winit::State>,
    surface: Option<WindowSurface>,
    painter: Option<egui_wgpu::Renderer>,
    last: Instant,
    repaint: Option<Instant>,
    error: Option<Error>,
}

impl Desktop<'_> {
    fn draw(&mut self) -> Result<()> {
        let Some(window) = self.window.as_ref() else {
            return Ok(());
        };
        if window.inner_size().width == 0 || window.inner_size().height == 0 {
            self.repaint = None;
            return Ok(());
        }
        let now = Instant::now();
        self.app
            .advance(now.duration_since(self.last).as_secs_f64())?;
        self.last = now;
        let session = self
            .app
            .engine_mut()
            .services_mut()
            .get_mut::<ProjectSession>()
            .ok_or_else(|| Error("missing project session".into()))?;
        let input = self.input.as_mut().expect("window input");
        let painter = self.painter.as_mut().expect("window painter");
        let surface = self.surface.as_mut().expect("window surface");
        let size = surface.size();
        let context = &self.context;
        let ui = &mut self.ui;
        let mut repaint = None;
        let mut freed = Vec::new();
        let presented = surface.paint(|device, queue, encoder, view| {
            let output = context.run(input.take_egui_input(window), |ctx| ui.ui(ctx, session));
            input.handle_platform_output(window, output.platform_output);
            repaint = output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .and_then(|viewport| Instant::now().checked_add(viewport.repaint_delay));
            let jobs = context.tessellate(output.shapes, output.pixels_per_point);
            let screen = egui_wgpu::ScreenDescriptor {
                size_in_pixels: size,
                pixels_per_point: output.pixels_per_point,
            };
            for (id, delta) in &output.textures_delta.set {
                painter.update_texture(device, queue, *id, delta);
            }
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
            freed = output.textures_delta.free;
            Ok(())
        })?;
        for id in &freed {
            painter.free_texture(id);
        }
        self.repaint = if presented {
            repaint
        } else {
            Some(Instant::now() + Duration::from_millis(32))
        };
        Ok(())
    }

    fn release_window(&mut self) {
        self.painter = None;
        self.surface = None;
        self.input = None;
        self.window = None;
        self.repaint = None;
        self.context = egui::Context::default();
    }
}

impl ApplicationHandler for Desktop<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let result = (|| -> Result<_> {
            let window = Arc::new(
                event_loop
                    .create_window(
                        Window::default_attributes()
                            .with_title("AXIOM Engine")
                            .with_inner_size(LogicalSize::new(1200.0, 800.0))
                            .with_min_inner_size(LogicalSize::new(640.0, 400.0)),
                    )
                    .map_err(|error| Error(error.to_string()))?,
            );
            let surface = pollster::block_on(WindowSurface::new(window.clone()))?;
            self.context.set_visuals(if self.ui.dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            self.context.set_zoom_factor(self.ui.zoom);
            let input = egui_winit::State::new(
                self.context.clone(),
                egui::ViewportId::ROOT,
                window.as_ref(),
                Some(window.scale_factor() as f32),
                window.theme(),
                None,
            );
            let painter =
                egui_wgpu::Renderer::new(surface.device(), surface.format(), None, 1, false);
            Ok((window, surface, input, painter))
        })();
        match result {
            Ok((window, surface, input, painter)) => {
                self.surface = Some(surface);
                self.input = Some(input);
                self.painter = Some(painter);
                self.last = Instant::now();
                window.request_redraw();
                self.window = Some(window);
            }
            Err(error) => {
                self.error = Some(error);
                event_loop.exit();
            }
        }
    }

    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.release_window();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = self
            .window
            .as_ref()
            .filter(|window| window.id() == id)
            .cloned()
        else {
            return;
        };
        let response = self
            .input
            .as_mut()
            .expect("window input")
            .on_window_event(&window, &event);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.surface
                    .as_mut()
                    .expect("window surface")
                    .resize(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    self.error = Some(error);
                    event_loop.exit();
                }
            }
            _ => {
                if response.repaint {
                    window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(time) = self.repaint {
            if time <= Instant::now() {
                self.repaint = None;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
            } else {
                event_loop.set_control_flow(ControlFlow::WaitUntil(time));
            }
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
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
