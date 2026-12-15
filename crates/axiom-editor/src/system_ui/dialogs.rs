//! Native OS dialogs for projects and scenes (Windows Explorer dialogs,
//! macOS panels, the desktop portal or zenity on Linux). Every dialog is
//! owned by the editor window, so it opens on top of it and stays there
//! while it is open.
use super::FileMode;
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::path::{Path, PathBuf};
use winit::window::Window;

/// Where a dialog starts: next to the open project, or in its Scenes.
pub(super) struct Start<'a> {
    /// The open project's asset root.
    pub root: &'a Path,
    /// The open project's folder.
    pub project: &'a Path,
    pub project_name: &'a str,
}

fn file_dialog(title: &str, directory: &Path, parent: Option<&Window>) -> FileDialog {
    let mut dialog = FileDialog::new()
        .set_title(title)
        .set_directory(directory)
        .set_can_create_directories(true);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog
}

/// The path picked for `mode`, or None when cancelled. New and Save
/// Project As ask for a location and a name (the project folder to
/// create), Open for a project folder, Save Scene for a scene file.
pub(super) fn choose(
    mode: FileMode,
    start: &Start<'_>,
    parent: Option<&Window>,
) -> Option<PathBuf> {
    let beside = start.project.parent().unwrap_or(start.project);
    match mode {
        FileMode::NewProject => file_dialog("Новый проект — папка и имя проекта", beside, parent)
            .set_file_name("Новый проект")
            .save_file(),
        FileMode::SaveProjectAs => {
            file_dialog("Сохранить проект как — папка и имя копии", beside, parent)
                .set_file_name(format!("{} копия", start.project_name))
                .save_file()
        }
        FileMode::OpenProject => file_dialog("Открыть проект", beside, parent).pick_folder(),
        FileMode::SaveScene => {
            let scenes = start.root.join("Scenes");
            let directory = if scenes.is_dir() {
                scenes
            } else {
                start.root.to_path_buf()
            };
            file_dialog("Сохранить сцену", &directory, parent)
                .add_filter("Сцена AXIOM", &["ascene"])
                .set_file_name("Scene.ascene")
                .save_file()
        }
    }
}

/// «Unsaved changes will be lost. Continue?»
pub(super) fn confirm_discard(parent: Option<&Window>) -> bool {
    let mut dialog = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("Несохранённые изменения")
        .set_description("Изменения текущей сцены не сохранены и будут потеряны. Продолжить?")
        .set_buttons(MessageButtons::YesNo);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog.show() == MessageDialogResult::Yes
}

/// Closing with unsaved changes: Some(true) save first, Some(false) quit
/// without saving, None cancel.
pub(super) fn save_before_exit(scene: &str, parent: Option<&Window>) -> Option<bool> {
    let mut dialog = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("Сохранить изменения?")
        .set_description(format!(
            "В сцене «{scene}» есть несохранённые изменения. Сохранить их перед выходом?"
        ))
        .set_buttons(MessageButtons::YesNoCancel);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    match dialog.show() {
        MessageDialogResult::Yes => Some(true),
        MessageDialogResult::No => Some(false),
        _ => None,
    }
}

/// Show why a project action failed.
pub(super) fn error(text: &str, parent: Option<&Window>) {
    let mut dialog = MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title("AXIOM Engine")
        .set_description(text)
        .set_buttons(MessageButtons::Ok);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog.show();
}
