//! Replaceable project file explorer, confined to the active resource root.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const EXPLORER_ROLE: &str = "explorer";
pub const EXPLORER_REVISION: u32 = 1;
pub static EXPLORER_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];
const MAX_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 16;

pub trait ExplorerView {
    fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession);
}

#[derive(Clone, Copy)]
pub struct ExplorerDriver {
    pub create: fn() -> Box<dyn ExplorerView>,
}

pub struct SystemExplorer;
impl Plugin for SystemExplorer {
    fn name(&self) -> &'static str {
        EXPLORER_ROLE
    }

    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(ExplorerDriver {
            create: || Box::new(Explorer::default()),
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemExplorer,
        EXPLORER_REVISION,
        "system_explorer",
        1,
        &EXPLORER_REQUIREMENTS,
    )
}

#[derive(Clone)]
struct Entry {
    path: PathBuf,
    directory: bool,
}

impl Entry {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Default)]
struct Listing {
    directories: BTreeMap<PathBuf, Vec<Entry>>,
    truncated: bool,
    inaccessible: bool,
}

impl Listing {
    /// Bounded host-side directory snapshot. Do not follow symlinks or
    /// directory aliases outside the canonical resource root.
    fn scan(root: &Path) -> Result<Self> {
        let root = root
            .canonicalize()
            .map_err(|error| Error(error.to_string()))?;
        let mut listing = Self::default();
        let mut pending = vec![(PathBuf::new(), 0)];
        let mut visited = BTreeSet::new();
        let mut count = 0;
        while let Some((relative, depth)) = pending.pop() {
            let Ok(directory) = root.join(&relative).canonicalize() else {
                listing.inaccessible = true;
                continue;
            };
            if !directory.starts_with(&root) || !visited.insert(directory.clone()) {
                continue;
            }
            let entries = match std::fs::read_dir(&directory) {
                Ok(entries) => entries,
                Err(error) if relative.as_os_str().is_empty() => {
                    return Err(Error(error.to_string()))
                }
                Err(_) => {
                    listing.inaccessible = true;
                    continue;
                }
            };
            let mut children = Vec::new();
            for entry in entries {
                if count >= MAX_ENTRIES {
                    listing.truncated = true;
                    break;
                }
                count += 1;
                let Ok(entry) = entry else {
                    listing.inaccessible = true;
                    continue;
                };
                let Ok(kind) = entry.file_type() else {
                    listing.inaccessible = true;
                    continue;
                };
                if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                    continue;
                }
                // Also reject aliases such as Windows junctions.
                let Ok(canonical) = entry.path().canonicalize() else {
                    listing.inaccessible = true;
                    continue;
                };
                let path = relative.join(entry.file_name());
                if !canonical.starts_with(&root) || canonical != root.join(&path) {
                    continue;
                }
                if kind.is_dir() {
                    if depth < MAX_DEPTH {
                        pending.push((path.clone(), depth + 1));
                    } else {
                        listing.truncated = true;
                    }
                }
                children.push(Entry {
                    path,
                    directory: kind.is_dir(),
                });
            }
            children.sort_by(|a, b| {
                b.directory
                    .cmp(&a.directory)
                    .then_with(|| a.path.cmp(&b.path))
            });
            listing.directories.insert(relative, children);
            if count >= MAX_ENTRIES {
                listing.truncated |= !pending.is_empty();
                break;
            }
        }
        Ok(listing)
    }

    fn entries(&self, path: &Path) -> &[Entry] {
        self.directories.get(path).map_or(&[], Vec::as_slice)
    }
}

#[derive(Default)]
struct Explorer {
    generation: Option<u64>,
    listing: Listing,
    directory: PathBuf,
    collapsed: BTreeSet<PathBuf>,
    error: String,
}

impl Explorer {
    fn refresh(&mut self, root: &Path) {
        match Listing::scan(root) {
            Ok(listing) => {
                self.listing = listing;
                if !self.listing.directories.contains_key(&self.directory) {
                    self.directory.clear();
                }
                self.error.clear();
            }
            Err(error) => {
                self.listing = Listing::default();
                self.directory.clear();
                self.error = error.to_string();
            }
        }
    }
}

fn file_icon(ui: &mut egui::Ui, folder: bool, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let r = rect.shrink(size * 0.13);
    if folder {
        let color = egui::Color32::from_rgb(204, 165, 88);
        let tab = egui::Rect::from_min_size(
            r.left_top(),
            egui::vec2(r.width() * 0.48, r.height() * 0.36),
        );
        p.rect_filled(tab, 2.0, color);
        let body = egui::Rect::from_min_max(r.min + egui::vec2(0.0, r.height() * 0.22), r.max);
        p.rect_filled(body, 2.0, color);
    } else {
        let color = ui.visuals().text_color();
        let stroke = egui::Stroke::new(1.3_f32, color);
        p.rect_stroke(r, 1.0, stroke, egui::StrokeKind::Inside);
        for i in [0.40, 0.62] {
            let y = r.top() + r.height() * i;
            p.line_segment(
                [
                    egui::pos2(r.left() + r.width() * 0.2, y),
                    egui::pos2(r.right() - r.width() * 0.2, y),
                ],
                stroke,
            );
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

impl ExplorerView for Explorer {
    fn ui(&mut self, ctx: &egui::Context, session: &mut ProjectSession) {
        if self.generation != Some(session.document_generation()) {
            self.generation = Some(session.document_generation());
            self.directory.clear();
            self.collapsed.clear();
            self.refresh(session.root());
        }
        egui::TopBottomPanel::bottom("project_explorer")
            .resizable(true)
            .default_height(190.0)
            .height_range(95.0..=360.0)
            .show(ctx, |ui| {
                ui.strong("Project");
                ui.separator();
                if ui.rect_contains_pointer(ui.max_rect())
                    && ui.input(|input| input.key_pressed(egui::Key::F5))
                {
                    self.refresh(session.root());
                    ui.ctx().request_repaint();
                }
                if self.listing.truncated || self.listing.inaccessible {
                    ui.small("Неполный список ресурсов");
                }
                if !self.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &self.error);
                }
                ui.horizontal_top(|ui| {
                    let tree_height = ui.available_height();
                    let tree_width = (ui.available_width() * 0.23).clamp(115.0, 230.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(tree_width, tree_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(tree_width);
                            let mut rows = Vec::new();
                            folder_rows(
                                &self.listing,
                                Path::new(""),
                                0,
                                &self.collapsed,
                                &mut rows,
                            );
                            let mut toggle = None;
                            let mut navigate = None;
                            egui::ScrollArea::both()
                                .id_salt("folder_tree")
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for (path, depth, has_children) in &rows {
                                        ui.push_id(path, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.add_space(*depth as f32 * 12.0);
                                                if *has_children {
                                                    let arrow = if self.collapsed.contains(path) {
                                                        "▶"
                                                    } else {
                                                        "▼"
                                                    };
                                                    if ui.small_button(arrow).clicked() {
                                                        toggle = Some(path.clone());
                                                    }
                                                } else {
                                                    ui.add_space(19.0);
                                                }
                                                file_icon(ui, true, 16.0);
                                                let name = path.file_name().map_or_else(
                                                    || "Assets".into(),
                                                    |name| name.to_string_lossy(),
                                                );
                                                if ui
                                                    .selectable_label(self.directory == *path, name)
                                                    .clicked()
                                                {
                                                    navigate = Some(path.clone());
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
                            if let Some(path) = navigate {
                                self.directory = path;
                                ui.ctx().request_repaint();
                            }
                        },
                    );
                    ui.separator();
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(if self.directory.as_os_str().is_empty() {
                            "Assets".to_owned()
                        } else {
                            format!("Assets / {}", self.directory.display())
                        });
                        let mut navigate = None;
                        let mut select = None;
                        egui::ScrollArea::vertical()
                            .id_salt("project_files")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    for entry in self.listing.entries(&self.directory) {
                                        ui.push_id(&entry.path, |ui| {
                                            let selected =
                                                session.selected_file().is_some_and(|file| {
                                                    file.relative_path == entry.path
                                                });
                                            let (rect, response) = ui.allocate_exact_size(
                                                egui::vec2(96.0, 72.0),
                                                egui::Sense::click(),
                                            );
                                            let color = if selected {
                                                ui.visuals().selection.bg_fill
                                            } else if response.hovered() {
                                                ui.visuals().widgets.hovered.bg_fill
                                            } else {
                                                egui::Color32::TRANSPARENT
                                            };
                                            ui.painter().rect_filled(rect, 3.0, color);
                                            let icon_rect = egui::Rect::from_center_size(
                                                rect.center_top() + egui::vec2(0.0, 23.0),
                                                egui::vec2(32.0, 32.0),
                                            );
                                            let mut child = ui.new_child(
                                                egui::UiBuilder::new().max_rect(icon_rect).layout(
                                                    egui::Layout::top_down(egui::Align::Center),
                                                ),
                                            );
                                            file_icon(&mut child, entry.directory, 32.0);
                                            let name = entry.name();
                                            let mut short: String = name.chars().take(13).collect();
                                            if short.len() < name.len() {
                                                short.push('…');
                                            }
                                            ui.painter().text(
                                                rect.center_bottom() - egui::vec2(0.0, 14.0),
                                                egui::Align2::CENTER_CENTER,
                                                short,
                                                egui::FontId::proportional(12.0),
                                                ui.visuals().text_color(),
                                            );
                                            if response.double_clicked() && entry.directory {
                                                navigate = Some(entry.path.clone());
                                            } else if response.clicked() && !entry.directory {
                                                select = Some(entry.path.clone());
                                            }
                                            response.on_hover_text(name);
                                        });
                                    }
                                });
                            });
                        if let Some(path) = navigate {
                            self.directory = path;
                            let mut parent = self.directory.parent();
                            while let Some(path) = parent {
                                self.collapsed.remove(path);
                                parent = path.parent();
                            }
                            ui.ctx().request_repaint();
                        }
                        if let Some(path) = select {
                            self.error = match session.select_file(&path) {
                                Ok(()) => String::new(),
                                Err(error) => error.to_string(),
                            };
                            ui.ctx().request_repaint();
                        }
                    });
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listing_contains_real_assets_and_stays_inside_root() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let listing = Listing::scan(&root).unwrap();
        assert!(listing
            .entries(Path::new(""))
            .iter()
            .any(|entry| entry.path == Path::new("demo.json") && !entry.directory));
        assert!(listing
            .entries(Path::new("scenes"))
            .iter()
            .any(|entry| !entry.directory));
        assert!(listing.directories.keys().all(|path| path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))));
        assert!(Listing::scan(&root.join("nonexistent-directory")).is_err());
    }
}
