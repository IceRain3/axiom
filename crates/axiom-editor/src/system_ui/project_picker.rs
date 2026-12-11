//! In-editor dialog for File → New / Open / Save Project As and naming a
//! new scene: recent projects, a folder browser and a name field. It
//! replaces native OS dialogs, which can open hidden behind the editor
//! window and leave it waiting.
use super::FileMode;
use crate::authoring::projects::{self, Recent};
use crate::shell::ProjectSession;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 2000;
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

pub(super) enum Choice {
    Cancel,
    Pick(PathBuf),
}

struct Entry {
    name: String,
    project: bool,
}

pub(super) struct ProjectPicker {
    mode: FileMode,
    folder: PathBuf,
    typed: String,
    name: String,
    entries: Vec<Entry>,
    error: String,
    recent: Vec<PathBuf>,
    drives: Vec<PathBuf>,
    /// Scenes are saved inside the asset root.
    root: PathBuf,
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// A file or folder name typed by the person.
fn valid_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Введите имя");
    }
    if name.len() > 64 || name == "." || name == ".." || name.contains(FORBIDDEN) {
        return Err("Имя не должно содержать / \\ : * ? \" < > |");
    }
    Ok(name)
}

fn empty_or_missing(path: &Path) -> bool {
    std::fs::read_dir(path).map_or(!path.exists(), |mut entries| entries.next().is_none())
}

impl ProjectPicker {
    pub(super) fn new(mode: FileMode, session: &ProjectSession) -> Self {
        let root = session.root().to_path_buf();
        let project = projects::project_folder(&root);
        let folder = match mode {
            FileMode::SaveScene => {
                let scenes = root.join("Scenes");
                if scenes.is_dir() {
                    scenes
                } else {
                    root.clone()
                }
            }
            _ => project
                .parent()
                .map(Path::to_path_buf)
                .or_else(home)
                .unwrap_or_else(|| project.clone()),
        };
        let name = match mode {
            FileMode::NewProject => "Новый проект".to_owned(),
            FileMode::SaveProjectAs => format!("{} копия", projects::project_name(&project)),
            FileMode::SaveScene => "Scene".to_owned(),
            FileMode::OpenProject => String::new(),
        };
        let recent = Recent::load()
            .projects
            .into_iter()
            .map(|project| project.folder)
            .filter(|folder| folder.is_dir())
            .collect();
        let drives = if cfg!(windows) {
            ('C'..='Z')
                .map(|letter| PathBuf::from(format!("{letter}:\\")))
                .filter(|drive| drive.is_dir())
                .collect()
        } else {
            Vec::new()
        };
        let mut picker = Self {
            mode,
            folder: PathBuf::new(),
            typed: String::new(),
            name,
            entries: Vec::new(),
            error: String::new(),
            recent,
            drives,
            root,
        };
        picker.go(folder);
        picker
    }

    pub(super) fn mode(&self) -> FileMode {
        self.mode
    }

    fn go(&mut self, folder: PathBuf) {
        match std::fs::read_dir(&folder) {
            Ok(read) => {
                let mut entries: Vec<Entry> = read
                    .flatten()
                    .filter(|entry| entry.path().is_dir())
                    .filter_map(|entry| {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        (!name.starts_with('.') && !name.starts_with('$')).then(|| Entry {
                            project: entry.path().join("assets").is_dir(),
                            name,
                        })
                    })
                    .take(MAX_ENTRIES)
                    .collect();
                entries.sort_by_key(|entry| entry.name.to_lowercase());
                self.entries = entries;
                self.typed = folder.display().to_string();
                self.folder = folder;
                self.error.clear();
            }
            Err(error) => {
                self.error = format!("Нельзя открыть {}: {error}", folder.display());
                self.typed = self.folder.display().to_string();
            }
        }
    }

    fn title(&self) -> &'static str {
        match self.mode {
            FileMode::NewProject => "Новый проект",
            FileMode::OpenProject => "Открыть проект",
            FileMode::SaveProjectAs => "Сохранить проект как",
            FileMode::SaveScene => "Сохранить сцену",
        }
    }

    /// The path the confirm button would pick, or why it cannot.
    fn target(&self) -> Result<PathBuf, String> {
        match self.mode {
            FileMode::OpenProject => {
                if self.folder.join("assets").is_dir() {
                    Ok(self.folder.clone())
                } else {
                    Err("Выберите папку проекта (в ней есть папка assets)".into())
                }
            }
            FileMode::NewProject | FileMode::SaveProjectAs => {
                let target = self.folder.join(valid_name(&self.name)?);
                if empty_or_missing(&target) {
                    Ok(target)
                } else {
                    Err(format!(
                        "Папка {} уже существует и не пуста",
                        target.display()
                    ))
                }
            }
            FileMode::SaveScene => {
                let name = valid_name(&self.name)?;
                let name = name.strip_suffix(".ascene").unwrap_or(name);
                let target = self.folder.join(format!("{name}.ascene"));
                let inside = self
                    .folder
                    .canonicalize()
                    .is_ok_and(|folder| folder.starts_with(&self.root));
                if !inside {
                    Err("Сцена сохраняется внутри папки проекта".into())
                } else if target.exists() {
                    Err(format!("{} уже существует", target.display()))
                } else {
                    Ok(target)
                }
            }
        }
    }

    pub(super) fn ui(&mut self, ctx: &egui::Context, dirty: bool) -> Option<Choice> {
        let mut choice = None;
        let mut go = None;
        let modal = egui::Modal::new(egui::Id::new("project_picker")).show(ctx, |ui| {
            ui.set_width(620.0);
            ui.heading(self.title());
            ui.add_space(4.0);
            if dirty && matches!(self.mode, FileMode::NewProject | FileMode::OpenProject) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "⚠ Изменения текущей сцены не сохранены и будут потеряны.",
                );
            }
            if self.mode == FileMode::OpenProject && !self.recent.is_empty() {
                ui.label("Недавние проекты");
                egui::ScrollArea::vertical()
                    .id_salt("recent")
                    .max_height(120.0)
                    .show(ui, |ui| {
                        for folder in &self.recent {
                            let text = format!(
                                "{}    {}",
                                projects::project_name(folder),
                                folder.display()
                            );
                            if ui.selectable_label(false, text).clicked() {
                                choice = Some(Choice::Pick(folder.clone()));
                            }
                        }
                    });
                ui.separator();
            }
            ui.horizontal(|ui| {
                let up = self.folder.parent().map(Path::to_path_buf);
                if ui
                    .add_enabled(up.is_some(), egui::Button::new("⬆"))
                    .on_hover_text("Вверх")
                    .clicked()
                {
                    go = up;
                }
                for drive in &self.drives {
                    let label = drive.display().to_string();
                    if ui
                        .selectable_label(
                            self.folder.starts_with(drive),
                            label.trim_end_matches('\\'),
                        )
                        .clicked()
                    {
                        go = Some(drive.clone());
                    }
                }
                let edit = ui
                    .add(egui::TextEdit::singleline(&mut self.typed).desired_width(f32::INFINITY));
                if edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                    go = Some(PathBuf::from(self.typed.trim()));
                }
            });
            egui::Frame::group(ui.style()).show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("folders")
                    .max_height(260.0)
                    .min_scrolled_height(260.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.entries.is_empty() {
                            ui.weak("Нет папок");
                        }
                        for entry in &self.entries {
                            let text = if entry.project {
                                format!("{}   — проект", entry.name)
                            } else {
                                entry.name.clone()
                            };
                            let response = ui.selectable_label(false, text);
                            let path = self.folder.join(&entry.name);
                            if response.double_clicked()
                                && entry.project
                                && self.mode == FileMode::OpenProject
                            {
                                choice = Some(Choice::Pick(path));
                            } else if response.clicked() {
                                go = Some(path);
                            }
                        }
                    });
            });
            if self.mode != FileMode::OpenProject {
                ui.horizontal(|ui| {
                    ui.label(if self.mode == FileMode::SaveScene {
                        "Имя сцены"
                    } else {
                        "Имя проекта"
                    });
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(320.0));
                });
            }
            let target = self.target();
            match &target {
                Ok(path) => {
                    let verb = match self.mode {
                        FileMode::OpenProject => "Откроется",
                        FileMode::SaveScene => "Будет сохранена",
                        _ => "Будет создана папка",
                    };
                    ui.weak(format!("{verb}: {}", path.display()));
                }
                Err(reason) => {
                    ui.weak(reason);
                }
            }
            if !self.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let confirm = match self.mode {
                    FileMode::NewProject => "Создать",
                    FileMode::OpenProject => "Открыть",
                    FileMode::SaveProjectAs | FileMode::SaveScene => "Сохранить",
                };
                if ui
                    .add_enabled(target.is_ok(), egui::Button::new(confirm))
                    .clicked()
                {
                    if let Ok(path) = &target {
                        choice = Some(Choice::Pick(path.clone()));
                    }
                }
                if ui.button("Отмена").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        if let Some(folder) = go {
            self.go(folder);
        }
        if choice.is_none() && modal.should_close() {
            choice = Some(Choice::Cancel);
        }
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked() {
        assert_eq!(valid_name("  My Game "), Ok("My Game"));
        assert!(valid_name("").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("..").is_err());
        let base = std::env::temp_dir().join(format!("axiom-picker-{}", std::process::id()));
        std::fs::create_dir_all(base.join("full/x")).unwrap();
        assert!(empty_or_missing(&base.join("missing")));
        assert!(!empty_or_missing(&base.join("full")));
        assert!(empty_or_missing(&base.join("full/x")));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn targets_follow_the_mode() {
        let base = std::env::temp_dir().join(format!("axiom-picker-t-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("Game/assets");
        std::fs::create_dir_all(root.join("Scenes")).unwrap();
        std::fs::write(root.join("Scenes/Main.ascene"), b"{}").unwrap();
        let session = ProjectSession::new(&root).unwrap();
        let root = root.canonicalize().unwrap();

        // Scenes are named inside the project and never overwrite.
        let mut scene = ProjectPicker::new(FileMode::SaveScene, &session);
        assert_eq!(scene.folder, root.join("Scenes"));
        assert_eq!(scene.target().unwrap(), root.join("Scenes/Scene.ascene"));
        scene.name = "Main".into();
        assert!(scene.target().is_err());
        scene.go(base.clone());
        scene.name = "Level".into();
        assert!(scene.target().is_err(), "outside the project");

        // New projects go into a new or empty folder next to this one.
        let mut new = ProjectPicker::new(FileMode::NewProject, &session);
        assert_eq!(new.folder, base.canonicalize().unwrap());
        new.name = "Game".into();
        assert!(new.target().is_err(), "an existing project");
        new.name = "Other".into();
        assert!(new.target().is_ok());

        // Only a folder with assets/ opens.
        let mut open = ProjectPicker::new(FileMode::OpenProject, &session);
        assert!(open.target().is_err());
        assert!(open
            .entries
            .iter()
            .any(|entry| entry.name == "Game" && entry.project));
        open.go(open.folder.join("Game"));
        assert!(open.target().is_ok());
        std::fs::remove_dir_all(base).unwrap();
    }
}
