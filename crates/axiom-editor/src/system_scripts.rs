//! Replaceable Scripts tool: author and attach external Rhai files.
use crate::shell::{ProjectSession, PROJECT_REVISION, PROJECT_ROLE};
use axiom_core::{Error, Plugin, PluginContext, Provider, Requirement, Result};
use axiom_game::behaviors::{validate_source, MAX_SOURCE_BYTES};
use axiom_project::Project;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCRIPTS_ROLE: &str = "scripts";
pub const SCRIPTS_REVISION: u32 = 2;
pub static SCRIPTS_REQUIREMENTS: [Requirement; 1] =
    [Requirement::new(PROJECT_ROLE, PROJECT_REVISION)];

const TEMPLATE: &str = "// AXIOM object behavior. Return the updated context.\nfn start(ctx) {\n    ctx\n}\n\nfn update(ctx) {\n    ctx.yaw += 45.0 * ctx.dt;\n    ctx\n}\n";

#[derive(Clone, Copy)]
pub struct ScriptDriver {
    pub inspect: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<()>,
    /// Append entries to the Inspector-owned component menu; true on action.
    pub add_menu: fn(&mut egui::Ui, &mut ProjectSession, u32) -> Result<bool>,
    pub inspect_file: fn(&mut egui::Ui, &mut ProjectSession, &Path) -> Result<()>,
}

struct SystemScripts;
impl Plugin for SystemScripts {
    fn name(&self) -> &'static str {
        SCRIPTS_ROLE
    }
    fn dependencies(&self) -> &'static [&'static str] {
        &[PROJECT_ROLE]
    }
    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.service(ScriptDriver {
            inspect,
            add_menu,
            inspect_file,
        })
    }
}

pub fn provider() -> Result<Provider<'static>> {
    Provider::new(
        SystemScripts,
        SCRIPTS_REVISION,
        "system_scripts",
        2,
        &SCRIPTS_REQUIREMENTS,
    )
}

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.scripts.contains_key(&id) {
        Some("A script is already attached.")
    } else if project.has_legacy_gameplay() {
        Some("Convert legacy Game Rules first.")
    } else if project.cameras.components.contains_key(&id)
        || project
            .scene
            .nodes
            .iter()
            .any(|node| node.parent == Some(id))
    {
        Some("Scripts currently require a non-camera leaf object.")
    } else {
        None
    }
}

fn attach(session: &mut ProjectSession, id: u32, path: String) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    session.set_script(id, Some(path))
}

fn create(session: &mut ProjectSession, id: u32) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let root = session.root().canonicalize().map_err(io)?;
    let directory = root.join("Scripts");
    if !directory.exists() {
        std::fs::create_dir(&directory).map_err(io)?;
    }
    if directory.canonicalize().map_err(io)? != directory || !directory.is_dir() {
        return Err(Error(
            "Scripts directory must be inside the project root".into(),
        ));
    }
    validate_source(TEMPLATE)?;
    for index in 0..100 {
        let name = if index == 0 {
            format!("Behavior_{id}.rhai")
        } else {
            format!("Behavior_{id}_{index}.rhai")
        };
        let relative = format!("Scripts/{name}");
        session.project().stage_script(id, Some(relative.clone()))?;
        let path = directory.join(name);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path);
        match file {
            Ok(mut file) => {
                let written = file.write_all(TEMPLATE.as_bytes()).map_err(io);
                drop(file);
                let result = written.and_then(|_| session.set_script(id, Some(relative)));
                if result.is_err() {
                    let _ = std::fs::remove_file(path);
                }
                return result;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io(error)),
        }
    }
    Err(Error("no unused script filename".into()))
}

#[derive(Clone)]
struct Draft {
    generation: u64,
    path: String,
    original: String,
    text: String,
    message: String,
}

fn save(session: &mut ProjectSession, draft: &mut Draft) -> Result<()> {
    if draft.generation != session.document_generation() {
        return Err(Error("project changed; reopen the script".into()));
    }
    validate_source(&draft.text)?;
    if Project::read_script(session.root(), &draft.path)? != draft.original {
        return Err(Error(
            "file changed outside editor; reload before saving".into(),
        ));
    }
    let path = Project::script_asset_path(session.root(), &draft.path)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error(error.to_string()))?
        .as_nanos();
    let temporary = path.with_extension(format!("rhai.{}.{stamp}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(io)?;
    let written = file
        .write_all(draft.text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(io);
    drop(file);
    let result = written.and_then(|_| std::fs::rename(&temporary, &path).map_err(io));
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result?;
    draft.original = draft.text.clone();
    session.script_source_changed()
}

fn source_ui(ui: &mut egui::Ui, session: &mut ProjectSession, path: &str) -> Result<()> {
    let ctx = ui.ctx().clone();
    let key = egui::Id::new(("script_source", path, session.document_generation()));
    let mut draft = match ctx.data(|data| data.get_temp::<Draft>(key)) {
        Some(draft) => draft,
        None => {
            let source = Project::read_script(session.root(), path)?;
            Draft {
                generation: session.document_generation(),
                path: path.into(),
                original: source.clone(),
                text: source,
                message: String::new(),
            }
        }
    };
    ui.label(path);
    ui.add(
        egui::TextEdit::multiline(&mut draft.text)
            .code_editor()
            .desired_rows(12)
            .desired_width(f32::INFINITY)
            .char_limit(MAX_SOURCE_BYTES),
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                draft.text != draft.original,
                egui::Button::new("Save Script"),
            )
            .clicked()
        {
            draft.message = match save(session, &mut draft) {
                Ok(()) => "Script saved".into(),
                Err(error) => error.to_string(),
            };
            ctx.request_repaint();
        }
        if ui.button("Reload").clicked() {
            match Project::read_script(session.root(), path) {
                Ok(source) => {
                    draft.original = source.clone();
                    draft.text = source;
                    draft.message.clear();
                }
                Err(error) => draft.message = error.to_string(),
            }
        }
    });
    if !draft.message.is_empty() {
        ui.small(&draft.message);
    }
    ctx.data_mut(|data| data.insert_temp(key, draft));
    Ok(())
}

fn inspect_file(ui: &mut egui::Ui, session: &mut ProjectSession, relative: &Path) -> Result<()> {
    if relative.extension().and_then(|ext| ext.to_str()) == Some("rhai") {
        let path = relative.to_string_lossy().replace('\\', "/");
        source_ui(ui, session, &path)?;
    }
    Ok(())
}

type Stamp = (u64, u64, u32);

#[derive(Clone)]
struct PendingAttach {
    stamp: Stamp,
    path: String,
    error: String,
}

fn conversion_key() -> egui::Id {
    egui::Id::new("legacy_script_conversion")
}

fn attachment_key() -> egui::Id {
    egui::Id::new("attach_script_dialog")
}

fn add_menu(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<bool> {
    ui.small("Scripts");
    let stamp = (session.document_generation(), session.revision(), id);
    let ctx = ui.ctx().clone();
    let reason = add_reason(session, id);
    for (create_new, label) in [(true, "New Script"), (false, "Existing Script...")] {
        let response = ui.add_enabled(reason.is_none(), egui::Button::new(label));
        let response = if let Some(reason) = reason {
            response.on_disabled_hover_text(reason)
        } else {
            response
        };
        if response.clicked() {
            ui.close_menu();
            if create_new {
                create(session, id)?;
            } else {
                ctx.data_mut(|data| {
                    data.insert_temp(
                        attachment_key(),
                        PendingAttach {
                            stamp,
                            path: String::new(),
                            error: String::new(),
                        },
                    );
                });
            }
            return Ok(true);
        }
    }
    if session.project().has_legacy_gameplay() && ui.button("Convert to Scripts...").clicked() {
        ctx.data_mut(|data| data.insert_temp(conversion_key(), stamp));
        ui.close_menu();
        return Ok(true);
    }
    Ok(false)
}

fn dialogs(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<()> {
    let ctx = ui.ctx().clone();
    let stamp = (session.document_generation(), session.revision(), id);
    let confirmation = conversion_key();
    let pending = ctx.data(|data| data.get_temp::<Stamp>(confirmation));
    if pending.is_some() && (pending != Some(stamp) || !session.project().has_legacy_gameplay()) {
        ctx.data_mut(|data| data.remove::<Stamp>(confirmation));
    } else if pending == Some(stamp) {
        let dialog = egui::Modal::new(confirmation).show(&ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading("Convert legacy gameplay?");
            ui.label("The old player, goals, pickup and rule bindings will be removed. Objects and all physics bodies stay. You can then attach scripts.");
            ui.label("External native hooks are not automatically translated.");
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() { Some(false) }
                else if ui.button("Convert").clicked() { Some(true) }
                else { None }
            }).inner
        });
        let choice = dialog
            .inner
            .or_else(|| dialog.should_close().then_some(false));
        if let Some(confirm) = choice {
            ctx.data_mut(|data| data.remove::<Stamp>(confirmation));
            if confirm {
                session.convert_legacy_gameplay(stamp.0, stamp.1)?;
            }
            ctx.request_repaint();
        }
    }
    let key = attachment_key();
    if let Some(mut pending) = ctx.data(|data| data.get_temp::<PendingAttach>(key)) {
        if pending.stamp != stamp || add_reason(session, id).is_some() {
            ctx.data_mut(|data| data.remove::<PendingAttach>(key));
            return Ok(());
        }
        let dialog = egui::Modal::new(key).show(&ctx, |ui| {
            ui.set_max_width(360.0);
            ui.heading("Attach Existing Script");
            ui.label("Relative .rhai asset path");
            ui.add(
                egui::TextEdit::singleline(&mut pending.path).hint_text("Scripts/Behavior.rhai"),
            );
            if !pending.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &pending.error);
            }
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    Some(false)
                } else if ui
                    .add_enabled(!pending.path.trim().is_empty(), egui::Button::new("Attach"))
                    .clicked()
                {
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
        if choice == Some(true) {
            match attach(session, id, pending.path.trim().replace('\\', "/")) {
                Ok(()) => ctx.data_mut(|data| data.remove::<PendingAttach>(key)),
                Err(error) => {
                    pending.error = error.to_string();
                    ctx.data_mut(|data| data.insert_temp(key, pending));
                }
            }
        } else if choice == Some(false) {
            ctx.data_mut(|data| data.remove::<PendingAttach>(key));
        } else {
            ctx.data_mut(|data| data.insert_temp(key, pending));
        }
        if choice.is_some() {
            ctx.request_repaint();
        }
    }
    Ok(())
}

fn inspect(ui: &mut egui::Ui, session: &mut ProjectSession, id: u32) -> Result<()> {
    dialogs(ui, session, id)?;
    if let Some(path) = session.project().scripts.get(&id).cloned() {
        ui.separator();
        egui::CollapsingHeader::new("Script (Rhai)")
            .default_open(true)
            .show(ui, |ui| {
                if let Err(error) = source_ui(ui, session, &path) {
                    ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                }
                if ui.button("Detach Script").clicked() {
                    match session.set_script(id, None) {
                        Ok(()) => ui.ctx().request_repaint(),
                        Err(error) => {
                            ui.colored_label(ui.visuals().error_fg_color, error.to_string());
                        }
                    }
                }
            });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_menu_attachment_preserves_existing_script() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        assert!(add_reason(&session, id).is_none());
        attach(&mut session, id, "Scripts/orb-player.rhai".into()).unwrap();
        assert!(add_reason(&session, id).is_some());
        assert!(attach(&mut session, id, "Scripts/orb-exit.rhai".into()).is_err());
        assert_eq!(
            session.project().scripts.get(&id).map(String::as_str),
            Some("Scripts/orb-player.rhai")
        );
        session.set_script(id, None).unwrap();
        assert!(add_reason(&session, id).is_none());
    }
}
