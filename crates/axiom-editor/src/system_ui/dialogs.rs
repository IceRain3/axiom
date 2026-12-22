//! Native OS dialogs for projects and scenes (Windows Explorer dialogs and
//! message boxes, macOS panels, the desktop portal or zenity on Linux).
//! They are owned by the editor window and run asynchronously: the editor
//! keeps drawing (and says that a system window is waiting) instead of
//! freezing inside the dialog, so a dialog can never leave it stuck.
use super::FileMode;
use crate::i18n::t;
use rfd::{AsyncFileDialog, AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

/// What an open dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// «Save changes?» before New / Open Project.
    SaveFirst(FileMode),
    /// Choosing the path for a project action.
    Choose(FileMode),
    /// «Save changes before closing?»
    Exit,
    /// An error message; nothing follows.
    Notice,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Yes,
    No,
    Cancel,
    Path(PathBuf),
}

/// A system dialog being shown.
pub(super) struct Pending {
    pub step: Step,
    future: Pin<Box<dyn Future<Output = Answer>>>,
}

impl Pending {
    fn new(step: Step, future: impl Future<Output = Answer> + 'static) -> Self {
        Self {
            step,
            future: Box::pin(future),
        }
    }

    /// The answer, once the person has closed the dialog.
    pub fn poll(&mut self, waker: &Waker) -> Option<Answer> {
        match self.future.as_mut().poll(&mut Context::from_waker(waker)) {
            Poll::Ready(answer) => Some(answer),
            Poll::Pending => None,
        }
    }
}

/// Wakes the event loop when a dialog makes progress.
struct Wakeup<T: 'static>(Mutex<EventLoopProxy<T>>, fn() -> T);

impl<T: Send + 'static> Wake for Wakeup<T> {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if let Ok(proxy) = self.0.lock() {
            let _ = proxy.send_event((self.1)());
        }
    }
}

/// A waker that sends `event()` to the event loop.
pub(super) fn waker<T: Send + 'static>(proxy: EventLoopProxy<T>, event: fn() -> T) -> Waker {
    Waker::from(Arc::new(Wakeup(Mutex::new(proxy), event)))
}

/// Where a dialog starts: next to the open project, or in its Scenes.
pub(super) struct Start<'a> {
    /// The open project's asset root.
    pub root: &'a Path,
    /// The open project's folder.
    pub project: &'a Path,
    pub project_name: &'a str,
}

fn file_dialog(title: &str, directory: &Path, parent: Option<&Window>) -> AsyncFileDialog {
    let mut dialog = AsyncFileDialog::new()
        .set_title(title)
        .set_directory(directory)
        .set_can_create_directories(true);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    dialog
}

fn path_of(handle: Option<rfd::FileHandle>) -> Answer {
    handle.map_or(Answer::Cancel, |handle| {
        Answer::Path(handle.path().to_path_buf())
    })
}

/// Ask for the path of `mode`. New and Save Project As ask for a location
/// and a name (the project folder to create), Open for a project folder,
/// Save Scene for a scene file.
pub(super) fn choose(mode: FileMode, start: &Start<'_>, parent: Option<&Window>) -> Pending {
    let beside = start.project.parent().unwrap_or(start.project);
    let step = Step::Choose(mode);
    match mode {
        FileMode::NewProject => {
            let picked = file_dialog(&t("Новый проект — папка и имя проекта"), beside, parent)
                .set_file_name(t("Новый проект"))
                .save_file();
            Pending::new(step, async move { path_of(picked.await) })
        }
        FileMode::SaveProjectAs => {
            let picked = file_dialog(
                &t("Сохранить проект как — папка и имя копии"),
                beside,
                parent,
            )
            .set_file_name(t(&format!("{} копия", start.project_name)))
            .save_file();
            Pending::new(step, async move { path_of(picked.await) })
        }
        FileMode::OpenProject => {
            let picked = file_dialog(&t("Открыть проект"), beside, parent).pick_folder();
            Pending::new(step, async move { path_of(picked.await) })
        }
        FileMode::SaveScene => {
            let scenes = start.root.join("Scenes");
            let directory = if scenes.is_dir() {
                scenes
            } else {
                start.root.to_path_buf()
            };
            let picked = file_dialog(&t("Сохранить сцену"), &directory, parent)
                .add_filter(t("Сцена AXIOM"), &["ascene"])
                .set_file_name("Scene.ascene")
                .save_file();
            Pending::new(step, async move { path_of(picked.await) })
        }
    }
}

fn message(
    level: MessageLevel,
    title: &str,
    text: &str,
    buttons: MessageButtons,
    parent: Option<&Window>,
) -> impl Future<Output = Answer> + 'static {
    let mut dialog = AsyncMessageDialog::new()
        .set_level(level)
        .set_title(t(title))
        .set_description(t(text))
        .set_buttons(buttons);
    if let Some(parent) = parent {
        dialog = dialog.set_parent(parent);
    }
    let shown = dialog.show();
    async move {
        match shown.await {
            MessageDialogResult::Yes | MessageDialogResult::Ok => Answer::Yes,
            MessageDialogResult::No => Answer::No,
            _ => Answer::Cancel,
        }
    }
}

/// «Save changes?» before New / Open Project: Yes saves and goes on, No
/// goes on without saving, Cancel stays.
pub(super) fn save_first(mode: FileMode, scene: &str, parent: Option<&Window>) -> Pending {
    let text = match mode {
        FileMode::NewProject => format!(
            "В сцене «{scene}» есть несохранённые изменения. Сохранить их перед созданием нового проекта?"
        ),
        _ => format!(
            "В сцене «{scene}» есть несохранённые изменения. Сохранить их перед открытием другого проекта?"
        ),
    };
    Pending::new(
        Step::SaveFirst(mode),
        message(
            MessageLevel::Warning,
            "Сохранить изменения?",
            &text,
            MessageButtons::YesNoCancel,
            parent,
        ),
    )
}

/// Closing with unsaved changes: Yes saves first, No quits, Cancel stays.
pub(super) fn save_before_exit(scene: &str, parent: Option<&Window>) -> Pending {
    Pending::new(
        Step::Exit,
        message(
            MessageLevel::Warning,
            "Сохранить изменения?",
            &format!("В сцене «{scene}» есть несохранённые изменения. Сохранить их перед выходом?"),
            MessageButtons::YesNoCancel,
            parent,
        ),
    )
}

/// Show why a project action failed.
pub(super) fn error(text: &str, parent: Option<&Window>) -> Pending {
    Pending::new(
        Step::Notice,
        message(
            MessageLevel::Error,
            "AXIOM Engine",
            text,
            MessageButtons::Ok,
            parent,
        ),
    )
}
