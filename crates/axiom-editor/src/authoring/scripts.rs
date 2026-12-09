//! Script rules shared by project commands: attaching, creating from the
//! template and saving Rhai sources without overwriting outside edits.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_game::behaviors::validate_source;
use axiom_project::Project;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const TEMPLATE: &str = "// AXIOM object behavior. Return the updated context.\nfn start(ctx) {\n    ctx\n}\n\nfn update(ctx) {\n    ctx.yaw += 45.0 * ctx.dt;\n    ctx\n}\n";

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

pub(crate) fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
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

pub(crate) fn attach(session: &mut ProjectSession, id: u32, path: String) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    session.set_script(id, Some(path))
}

fn script_name(input: &str) -> Result<String> {
    let name = input.trim().strip_suffix(".rhai").unwrap_or(input.trim());
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
    {
        return Err(Error(
            "Use a script name containing letters, digits, _ or -".into(),
        ));
    }
    let upper = name.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit())
    {
        return Err(Error("Reserved filename".into()));
    }
    Ok(format!("{name}.rhai"))
}

pub(crate) fn create(session: &mut ProjectSession, id: u32, name: &str) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    let name = script_name(name)?;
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
    let relative = format!("Scripts/{name}");
    session.project().stage_script(id, Some(relative.clone()))?;
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(io)?;
    let written = file.write_all(TEMPLATE.as_bytes()).map_err(io);
    drop(file);
    let result = written.and_then(|_| session.set_script(id, Some(relative)));
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    }
    result
}

/// Validate and atomically replace a script's source. `original` must match
/// the file on disk, so edits made elsewhere are never overwritten.
pub(crate) fn write_source(
    session: &mut ProjectSession,
    relative: &str,
    original: &str,
    text: &str,
) -> Result<()> {
    validate_source(text)?;
    if Project::read_script(session.root(), relative)? != original {
        return Err(Error(
            "file changed outside editor; reload before saving".into(),
        ));
    }
    let path = Project::script_asset_path(session.root(), relative)?;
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
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(io);
    drop(file);
    let result = written.and_then(|_| std::fs::rename(&temporary, &path).map_err(io));
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result?;
    session.script_source_changed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn script_names_are_root_confined_and_portable() {
        assert_eq!(
            script_name("PlayerMovement").unwrap(),
            "PlayerMovement.rhai"
        );
        assert_eq!(script_name("Rotate.rhai").unwrap(), "Rotate.rhai");
        for invalid in ["", "../Escape", "a/b", "CON", "COM1", "x:foo"] {
            assert!(script_name(invalid).is_err());
        }
    }

    #[test]
    fn component_menu_attachment_preserves_existing_script() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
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
