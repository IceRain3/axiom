//! Unity-style presentation of a bounded resource snapshot.
use super::{Entry, ExplorerView, Listing};
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use egui::{Color32, Pos2, Rect, Response, Sense, Ui, Vec2};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use super::thumbnails::Thumbnails;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    All,
    Folder,
    Scene,
    Image,
    Model,
    Audio,
    Code,
    Data,
    Other,
}

impl Kind {
    const FILTERS: [Self; 9] = [
        Self::All,
        Self::Folder,
        Self::Scene,
        Self::Image,
        Self::Model,
        Self::Audio,
        Self::Code,
        Self::Data,
        Self::Other,
    ];

    fn of(entry: &Entry) -> Self {
        if entry.directory {
            return Self::Folder;
        }
        let name = entry.name().to_lowercase();
        if name.ends_with(".ascene") || name.ends_with(".axiom.json") {
            return Self::Scene;
        }
        match entry
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "png" | "jpg" | "jpeg" | "bmp" | "tga" | "webp" | "gif" | "dds" | "ppm" => Self::Image,
            "obj" | "gltf" | "glb" | "fbx" | "dae" | "blend" => Self::Model,
            "wav" | "ogg" | "mp3" | "flac" => Self::Audio,
            "rs" | "wgsl" | "glsl" | "hlsl" | "lua" | "py" | "rhai" => Self::Code,
            "json" | "toml" | "yaml" | "yml" | "ron" | "txt" => Self::Data,
            _ => Self::Other,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Folder => "Folder",
            Self::Scene => "Scene",
            Self::Image => "Texture",
            Self::Model => "Model",
            Self::Audio => "Audio",
            Self::Code => "Script",
            Self::Data => "Data",
            Self::Other => "File",
        }
    }

    fn color(self, fallback: Color32) -> Color32 {
        match self {
            Self::Folder => Color32::from_rgb(211, 170, 82),
            Self::Scene => Color32::from_rgb(107, 172, 216),
            Self::Image => Color32::from_rgb(100, 175, 139),
            Self::Model => Color32::from_rgb(124, 159, 212),
            Self::Audio => Color32::from_rgb(184, 135, 205),
            Self::Code => Color32::from_rgb(113, 181, 184),
            Self::Data => Color32::from_rgb(183, 166, 133),
            _ => fallback,
        }
    }

    fn mark(self) -> &'static str {
        match self {
            Self::Scene => "SC",
            Self::Image => "IMG",
            Self::Model => "3D",
            Self::Audio => "♪",
            Self::Code => "</>",
            Self::Data => "{}",
            _ => "",
        }
    }
}

fn filtered<'a>(listing: &'a Listing, directory: &Path, query: &str, kind: Kind) -> Vec<&'a Entry> {
    let query = query.trim().to_lowercase();
    let matches = |entry: &&Entry| {
        (kind == Kind::All || Kind::of(entry) == kind)
            && entry.path.to_string_lossy().to_lowercase().contains(&query)
    };
    if query.is_empty() && kind == Kind::All {
        return listing.entries(directory).iter().collect();
    }
    let mut entries: Vec<_> = listing
        .directories
        .values()
        .flatten()
        .filter(matches)
        .collect();
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.path.cmp(&b.path))
    });
    entries
}

#[derive(Default)]
struct Navigation {
    directory: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl Navigation {
    fn go(&mut self, path: PathBuf) {
        if path != self.directory {
            if self.back.len() >= 128 {
                self.back.remove(0);
            }
            self.back.push(std::mem::replace(&mut self.directory, path));
            self.forward.clear();
        }
    }

    fn back(&mut self) {
        if let Some(path) = self.back.pop() {
            self.forward
                .push(std::mem::replace(&mut self.directory, path));
        }
    }

    fn forward(&mut self) {
        if let Some(path) = self.forward.pop() {
            self.back.push(std::mem::replace(&mut self.directory, path));
        }
    }

    fn reconcile(&mut self, listing: &Listing) {
        while !listing.directories.contains_key(&self.directory) && self.directory.pop() {}
        self.back
            .retain(|path| listing.directories.contains_key(path));
        self.forward
            .retain(|path| listing.directories.contains_key(path));
    }
}

pub(super) struct Explorer {
    generation: Option<u64>,
    script_paths: std::collections::BTreeMap<u32, String>,
    listing: Listing,
    navigation: Navigation,
    collapsed: BTreeSet<PathBuf>,
    folder_selection: Option<PathBuf>,
    query: String,
    kind: Kind,
    list: bool,
    tile: f32,
    tree_width: f32,
    new_folder: Option<String>,
    error: String,
    thumbnails: Thumbnails,
}

impl Default for Explorer {
    fn default() -> Self {
        Self {
            generation: None,
            script_paths: Default::default(),
            listing: Listing::default(),
            navigation: Navigation::default(),
            collapsed: BTreeSet::new(),
            folder_selection: None,
            query: String::new(),
            kind: Kind::All,
            list: false,
            tile: 90.0,
            tree_width: 175.0,
            new_folder: None,
            error: String::new(),
            thumbnails: Thumbnails::default(),
        }
    }
}

#[derive(Clone)]
enum Action {
    Navigate(PathBuf),
    Select(Entry),
    OpenScene(PathBuf),
    Reveal(PathBuf),
}

impl Explorer {
    fn refresh(&mut self, root: &Path) {
        self.thumbnails.invalidate();
        match Listing::scan(root) {
            Ok(listing) => {
                self.navigation.reconcile(&listing);
                self.listing = listing;
                self.collapsed
                    .retain(|path| self.listing.directories.contains_key(path));
                self.error.clear();
            }
            Err(error) => {
                self.listing = Listing::default();
                self.navigation = Navigation::default();
                self.error = error.to_string();
            }
        }
        self.folder_selection = None;
    }

    fn reveal_ancestors(&mut self) {
        for parent in self.navigation.directory.ancestors() {
            self.collapsed.remove(parent);
        }
    }

    fn navigate(&mut self, path: PathBuf, session: &mut ProjectSession) {
        if !self.listing.directories.contains_key(&path) {
            self.error = "Папка недоступна. Обновите список ресурсов.".into();
            return;
        }
        self.navigation.go(path);
        self.query.clear();
        self.kind = Kind::All;
        self.folder_selection = None;
        let _ = session.select(None);
        self.reveal_ancestors();
    }

    fn toolbar(&mut self, ui: &mut Ui, session: &mut ProjectSession) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.navigation.back.is_empty(), egui::Button::new("◀"))
                .on_hover_text("Назад")
                .clicked()
            {
                self.navigation.back();
                self.clear_search_selection(session);
            }
            if ui
                .add_enabled(!self.navigation.forward.is_empty(), egui::Button::new("▶"))
                .on_hover_text("Вперёд")
                .clicked()
            {
                self.navigation.forward();
                self.clear_search_selection(session);
            }
            if ui
                .add_enabled(
                    !self.navigation.directory.as_os_str().is_empty(),
                    egui::Button::new("↑"),
                )
                .on_hover_text("На уровень выше")
                .clicked()
            {
                let parent = self
                    .navigation
                    .directory
                    .parent()
                    .unwrap_or(Path::new(""))
                    .to_path_buf();
                self.navigate(parent, session);
            }
            if ui.button("↻").on_hover_text("Обновить (F5)").clicked() {
                self.refresh(session.root());
            }
            ui.separator();
            if ui.button("+ Folder").clicked() {
                self.new_folder = Some("New Folder".into());
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text("Search Assets")
                    .desired_width(140.0),
            );
            if !self.query.is_empty() && ui.small_button("×").clicked() {
                self.query.clear();
            }
            egui::ComboBox::from_id_salt("asset_kind")
                .selected_text(self.kind.label())
                .show_ui(ui, |ui| {
                    for kind in Kind::FILTERS {
                        ui.selectable_value(&mut self.kind, kind, kind.label());
                    }
                });
            ui.separator();
            ui.selectable_value(&mut self.list, true, "List");
            ui.selectable_value(&mut self.list, false, "Grid");
            if !self.list {
                ui.add(egui::Slider::new(&mut self.tile, 52.0..=150.0).show_value(false))
                    .on_hover_text("Размер значков");
            }
        });
        if let Some(name) = &mut self.new_folder {
            let mut create = false;
            let mut cancel = false;
            ui.horizontal_wrapped(|ui| {
                ui.label("Folder:");
                let response = ui.text_edit_singleline(name);
                create |= (response.has_focus() || response.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                create |= ui.button("Create").clicked();
                cancel |= ui.button("Cancel").clicked();
            });
            if create {
                let result = create_folder(session.root(), &self.navigation.directory, name);
                self.new_folder = None;
                match result {
                    Ok(path) => {
                        self.refresh(session.root());
                        self.navigate(path, session);
                    }
                    Err(error) => self.error = error.to_string(),
                }
            } else if cancel {
                self.new_folder = None;
            }
        }
    }

    fn clear_search_selection(&mut self, session: &mut ProjectSession) {
        self.query.clear();
        self.kind = Kind::All;
        self.folder_selection = None;
        let _ = session.select(None);
        self.reveal_ancestors();
    }

    fn breadcrumbs(&mut self, ui: &mut Ui, session: &mut ProjectSession) {
        let mut path = PathBuf::new();
        let mut target = None;
        ui.horizontal_wrapped(|ui| {
            if ui.small_button("Assets").clicked() {
                target = Some(path.clone());
            }
            for part in self.navigation.directory.components() {
                path.push(part.as_os_str());
                ui.label("›");
                if ui
                    .small_button(part.as_os_str().to_string_lossy())
                    .clicked()
                {
                    target = Some(path.clone());
                }
            }
        });
        if let Some(path) = target {
            self.navigate(path, session);
        }
    }

    fn tree(&mut self, ui: &mut Ui, session: &mut ProjectSession) {
        let mut rows = Vec::new();
        folder_rows(&self.listing, Path::new(""), 0, &self.collapsed, &mut rows);
        let mut target = None;
        let mut toggle = None;
        egui::ScrollArea::both()
            .id_salt("folder_tree")
            .auto_shrink([false, false])
            .show_rows(ui, 22.0, rows.len(), |ui, range| {
                for (path, depth, children) in &rows[range] {
                    ui.push_id(path, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(*depth as f32 * 12.0);
                            if *children {
                                let glyph = if self.collapsed.contains(path) {
                                    "▶"
                                } else {
                                    "▼"
                                };
                                if ui.small_button(glyph).clicked() {
                                    toggle = Some(path.clone());
                                }
                            } else {
                                ui.add_space(19.0);
                            }
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            paint_icon(ui, rect, Kind::Folder);
                            let name = path
                                .file_name()
                                .map_or_else(|| "Assets".into(), |name| name.to_string_lossy());
                            if ui
                                .selectable_label(self.navigation.directory == *path, name)
                                .clicked()
                            {
                                target = Some(path.clone());
                            }
                        });
                    });
                }
            });
        if let Some(path) = toggle {
            if !self.collapsed.remove(&path) {
                self.collapsed.insert(path);
            }
            ui.ctx().request_repaint();
        }
        if let Some(path) = target {
            self.navigate(path, session);
            ui.ctx().request_repaint();
        }
    }

    fn contents(&mut self, ui: &mut Ui, session: &mut ProjectSession) -> Option<Action> {
        let entries = filtered(
            &self.listing,
            &self.navigation.directory,
            &self.query,
            self.kind,
        );
        let searching = !self.query.trim().is_empty() || self.kind != Kind::All;
        if searching {
            ui.small(format!("All Assets — {} results", entries.len()));
        }
        if entries.is_empty() {
            ui.weak(if searching {
                "No matching assets"
            } else {
                "Empty folder"
            });
            return None;
        }
        let mut action = None;
        let selected_file = session
            .selected_file()
            .map(|file| file.relative_path.as_path());
        let selected_folder = self.folder_selection.as_deref();
        let selected = |entry: &Entry| {
            selected_file == Some(entry.path.as_path())
                || (session.selected().is_none()
                    && selected_file.is_none()
                    && selected_folder == Some(entry.path.as_path()))
        };
        let root = session.root();
        let thumbnails = &mut self.thumbnails;
        let width = ui.available_width().max(1.0);
        let tile = self.tile.min(width);
        let spacing = ui.spacing().item_spacing.x;
        let columns = ((width + spacing) / (tile + spacing)).floor().max(1.0) as usize;
        let rows = if self.list {
            entries.len()
        } else {
            entries.len().div_ceil(columns)
        };
        let row_height = if self.list { 24.0 } else { tile + 20.0 };
        let list = self.list;
        egui::ScrollArea::vertical()
            .id_salt("assets_content")
            .auto_shrink([false, false])
            .show_rows(ui, row_height, rows, |ui, range| {
                for row in range {
                    if list {
                        let entry = entries[row];
                        ui.push_id(&entry.path, |ui| {
                            let response = asset_row(ui, entry, selected(entry), searching);
                            asset_action(response, entry, &mut action);
                        });
                    } else {
                        ui.horizontal(|ui| {
                            for entry in
                                &entries[row * columns..((row + 1) * columns).min(entries.len())]
                            {
                                ui.push_id(&entry.path, |ui| {
                                    let response = asset_tile(
                                        ui,
                                        entry,
                                        selected(entry),
                                        tile,
                                        root,
                                        thumbnails,
                                    );
                                    asset_action(response, entry, &mut action);
                                });
                            }
                        });
                    }
                }
            });
        action
    }

    fn apply(&mut self, action: Action, session: &mut ProjectSession) {
        let result = match action {
            Action::Navigate(path) => {
                self.navigate(path, session);
                return;
            }
            Action::Select(entry) if entry.directory => {
                self.folder_selection = Some(entry.path);
                session.select(None)
            }
            Action::Select(entry) => {
                self.folder_selection = None;
                session.select_file(&entry.path)
            }
            Action::OpenScene(path) => {
                let root = session.root().to_path_buf();
                checked_path(&root, &path, false).and_then(|path| session.open(&path, &root))
            }
            Action::Reveal(path) => reveal_folder(session.root(), &path),
        };
        self.error = result
            .err()
            .map_or_else(String::new, |error| error.to_string());
    }
}

impl ExplorerView for Explorer {
    fn ui(&mut self, ui: &mut Ui, session: &mut ProjectSession) {
        if self.script_paths != session.project().scripts {
            self.script_paths = session.project().scripts.clone();
            self.refresh(session.root());
        }
        if self.generation != Some(session.document_generation()) {
            self.generation = Some(session.document_generation());
            self.navigation = Navigation::default();
            self.collapsed.clear();
            self.query.clear();
            self.kind = Kind::All;
            self.new_folder = None;
            self.refresh(session.root());
            // Only the root starts expanded; descendants open as needed.
            self.collapsed.extend(
                self.listing
                    .directories
                    .keys()
                    .filter(|path| !path.as_os_str().is_empty())
                    .cloned(),
            );
        }
        if ui.rect_contains_pointer(ui.max_rect())
            && ui.input(|input| input.key_pressed(egui::Key::F5))
        {
            self.refresh(session.root());
        }
        self.thumbnails.poll(ui.ctx());
        self.toolbar(ui, session);
        ui.separator();
        self.breadcrumbs(ui, session);
        if self.listing.truncated || self.listing.inaccessible {
            ui.small("Неполный список ресурсов");
        }
        if !self.error.is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, &self.error);
        }
        let available = ui.available_size();
        let mut action = None;
        if available.x >= 250.0 && available.y >= 28.0 {
            ui.horizontal_top(|ui| {
                let width = self.tree_width.clamp(80.0, (available.x - 100.0).max(80.0));
                ui.allocate_ui_with_layout(
                    Vec2::new(width, available.y),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(width);
                        self.tree(ui, session);
                    },
                );
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::new(7.0, available.y), Sense::drag());
                ui.painter().vline(
                    rect.center().x,
                    rect.y_range(),
                    (1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                );
                if response.dragged() {
                    self.tree_width = (width + response.drag_delta().x).max(80.0);
                    ui.ctx().request_repaint();
                }
                response.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    action = self.contents(ui, session);
                });
            });
        } else {
            action = self.contents(ui, session);
        }
        if let Some(action) = action {
            self.apply(action, session);
            ui.ctx().request_repaint();
        }
    }
}

fn folder_rows(
    listing: &Listing,
    path: &Path,
    depth: usize,
    collapsed: &BTreeSet<PathBuf>,
    rows: &mut Vec<(PathBuf, usize, bool)>,
) {
    let has_children = listing.entries(path).iter().any(|entry| entry.directory);
    rows.push((path.to_path_buf(), depth, has_children));
    if !collapsed.contains(path) {
        for entry in listing.entries(path).iter().filter(|entry| entry.directory) {
            folder_rows(listing, &entry.path, depth + 1, collapsed, rows);
        }
    }
}

fn paint_icon(ui: &Ui, rect: Rect, kind: Kind) {
    let painter = ui.painter_at(rect);
    let r = rect.shrink(rect.width().min(rect.height()) * 0.12);
    let color = kind.color(ui.visuals().text_color());
    if kind == Kind::Folder {
        let tab = Rect::from_min_size(r.min, Vec2::new(r.width() * 0.48, r.height() * 0.33));
        painter.rect_filled(tab, 2.0, color);
        let body = Rect::from_min_max(r.min + Vec2::new(0.0, r.height() * 0.22), r.max);
        painter.rect_filled(body, 3.0, color);
    } else {
        let stroke = egui::Stroke::new(1.4_f32, color);
        painter.rect_stroke(r, 2.0, stroke, egui::StrokeKind::Inside);
        painter.text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            kind.mark(),
            egui::FontId::proportional((r.height() * 0.34).clamp(7.0, 20.0)),
            color,
        );
    }
}

fn paint_selection(ui: &Ui, response: &Response, selected: bool) {
    let color = if selected {
        ui.visuals().selection.bg_fill
    } else if response.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    ui.painter_at(response.rect)
        .rect_filled(response.rect, 3.0, color);
}

fn asset_row(ui: &mut Ui, entry: &Entry, selected: bool, searching: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
    paint_selection(ui, &response, selected);
    let kind = Kind::of(entry);
    let icon = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        Vec2::splat(20.0),
    );
    paint_icon(ui, icon, kind);
    let name = if searching {
        entry.path.display().to_string()
    } else {
        entry.name()
    };
    let painter = ui.painter_at(rect);
    painter.text(
        Pos2::new(rect.left() + 29.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    response
}

fn asset_tile(
    ui: &mut Ui,
    entry: &Entry,
    selected: bool,
    tile: f32,
    root: &Path,
    thumbnails: &mut Thumbnails,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(tile, tile + 20.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    paint_selection(ui, &response, selected);
    let icon_size = (tile - 15.0).max(12.0);
    let icon = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + tile * 0.5),
        Vec2::splat(icon_size),
    );
    let kind = Kind::of(entry);
    let preview = if kind == Kind::Image {
        thumbnails.get(ui.ctx(), root, &entry.path)
    } else {
        None
    };
    let painter = ui.painter_at(rect);
    if let Some(texture) = preview {
        let size = texture.size_vec2();
        let scale = (icon.width() / size.x).min(icon.height() / size.y);
        painter.image(
            texture.id(),
            Rect::from_center_size(icon.center(), size * scale),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        paint_icon(ui, icon, kind);
    }
    let name = entry.name();
    let limit = (tile / 7.0).max(4.0) as usize;
    let mut short: String = name.chars().take(limit).collect();
    if name.chars().count() > limit {
        short.push('…');
    }
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 12.0),
        egui::Align2::CENTER_CENTER,
        short,
        egui::FontId::proportional(12.0),
        ui.visuals().text_color(),
    );
    response
}

fn asset_action(response: Response, entry: &Entry, action: &mut Option<Action>) {
    if response.double_clicked() {
        if entry.directory {
            *action = Some(Action::Navigate(entry.path.clone()));
        } else if Kind::of(entry) == Kind::Scene {
            *action = Some(Action::OpenScene(entry.path.clone()));
        }
    } else if response.clicked() {
        *action = Some(Action::Select(entry.clone()));
    }
    response.context_menu(|ui| {
        if entry.directory && ui.button("Open Folder").clicked() {
            *action = Some(Action::Navigate(entry.path.clone()));
            ui.close_menu();
        }
        if Kind::of(entry) == Kind::Scene && ui.button("Open Scene").clicked() {
            *action = Some(Action::OpenScene(entry.path.clone()));
            ui.close_menu();
        }
        if ui.button("Show in File Manager").clicked() {
            let path = if entry.directory {
                entry.path.clone()
            } else {
                entry.path.parent().unwrap_or(Path::new("")).to_path_buf()
            };
            *action = Some(Action::Reveal(path));
            ui.close_menu();
        }
        if ui.button("Copy Relative Path").clicked() {
            ui.ctx().copy_text(entry.path.display().to_string());
            ui.close_menu();
        }
    });
    response.on_hover_text(entry.path.display().to_string());
}

/// Only operate on real paths under the existing canonical resource root.
pub(super) fn checked_path(root: &Path, relative: &Path, directory: bool) -> Result<PathBuf> {
    if relative
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(Error("expected a relative resource path".into()));
    }
    let root = root
        .canonicalize()
        .map_err(|error| Error(error.to_string()))?;
    let joined = root.join(relative);
    let path = joined
        .canonicalize()
        .map_err(|error| Error(error.to_string()))?;
    if path != joined || !path.starts_with(&root) {
        return Err(Error("resource is outside project root or an alias".into()));
    }
    if (directory && !path.is_dir()) || (!directory && !path.is_file()) {
        return Err(Error("unexpected resource type".into()));
    }
    Ok(path)
}

fn create_folder(root: &Path, parent: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        || !matches!(
            Path::new(name).components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        )
    {
        return Err(Error("invalid folder name".into()));
    }
    let parent_path = checked_path(root, parent, true)?;
    std::fs::create_dir(parent_path.join(name)).map_err(|error| Error(error.to_string()))?;
    Ok(parent.join(name))
}

fn reveal_folder(root: &Path, relative: &Path) -> Result<()> {
    let path = checked_path(root, relative, true)?;
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    command
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|error| Error(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_includes_nested_assets_and_filters_types() {
        let listing =
            Listing::scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")).unwrap();
        let results = filtered(&listing, Path::new(""), "orb-run", Kind::Scene);
        assert!(results
            .iter()
            .any(|entry| entry.path.ends_with("orb-run.ascene")));
        assert!(results.iter().all(|entry| Kind::of(entry) == Kind::Scene));
        assert!(filtered(&listing, Path::new(""), "not_a_real_asset_zz", Kind::All).is_empty());
    }

    #[test]
    fn navigation_history_has_standard_browser_semantics() {
        let mut nav = Navigation::default();
        nav.go("one".into());
        nav.go("two".into());
        nav.back();
        assert_eq!(nav.directory, Path::new("one"));
        nav.forward();
        assert_eq!(nav.directory, Path::new("two"));
        nav.back();
        nav.go("three".into());
        assert!(nav.forward.is_empty());
    }

    #[test]
    fn folder_creation_is_confined_and_does_not_overwrite() {
        let root = std::env::temp_dir().join(format!(
            "axiom-browser-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir(&root).unwrap();
        assert!(create_folder(&root, Path::new(""), "Textures").is_ok());
        assert!(create_folder(&root, Path::new(""), "Textures").is_err());
        assert!(create_folder(&root, Path::new(""), "../outside").is_err());
        assert!(create_folder(&root, Path::new(".."), "outside").is_err());
        assert!(root.join("Textures").is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }
}
