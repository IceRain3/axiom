//! Script rules shared by project commands: attaching, creating from the
//! template and saving Rhai sources without overwriting outside edits.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_game::behaviors::validate_source;
use axiom_project::Project;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

/// A new script (Unity's NewBehaviourScript): a public field and the
/// usual lifecycle functions. Every function gets ctx and returns it.
pub(crate) const TEMPLATE: &str = "// AXIOM script. ctx is this object and everything around it.
// Fields from fn fields() are set per object in the Inspector.
fn fields() {
    #{
        speed: 45.0,
    }
}

// Once, before the first update.
fn start(ctx) {
}

// Every tick, 60 times a second.
fn update(ctx) {
    ctx.yaw += ctx.fields.speed * ctx.dt;
}
";

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

pub(crate) fn add_reason(session: &ProjectSession, id: u32) -> Option<&'static str> {
    let project = session.project();
    if project.scripts_of(id).len() >= axiom_game::behaviors::MAX_SCRIPTS_PER_OBJECT {
        Some("The object holds the most scripts it can.")
    } else if project.has_legacy_gameplay() {
        Some("Convert legacy Game Rules first.")
    } else {
        None
    }
}

pub(crate) fn attach(session: &mut ProjectSession, id: u32, path: String) -> Result<()> {
    if let Some(reason) = add_reason(session, id) {
        return Err(Error(reason.into()));
    }
    session.add_script(id, path.clone())?;
    session.script_used(&path);
    Ok(())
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
    session.project().stage_add_script(id, relative.clone())?;
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(io)?;
    let written = file.write_all(TEMPLATE.as_bytes()).map_err(io);
    drop(file);
    let result = written.and_then(|_| session.add_script(id, relative.clone()));
    if result.is_err() {
        let _ = std::fs::remove_file(path);
    } else {
        session.script_used(&relative);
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
    fn objects_hold_several_scripts_with_fields_order_and_switches() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        assert!(add_reason(&session, id).is_none());
        attach(&mut session, id, "Scripts/orb-player.rhai".into()).unwrap();
        // More scripts, the same one twice too.
        attach(&mut session, id, "Scripts/orb-exit.rhai".into()).unwrap();
        attach(&mut session, id, "Scripts/orb-exit.rhai".into()).unwrap();
        let paths = |session: &ProjectSession| -> Vec<String> {
            session
                .project()
                .scripts_of(id)
                .iter()
                .map(|script| script.path.clone())
                .collect()
        };
        assert_eq!(
            paths(&session),
            [
                "Scripts/orb-player.rhai",
                "Scripts/orb-exit.rhai",
                "Scripts/orb-exit.rhai"
            ]
        );
        session.move_script(id, 0, 2).unwrap();
        assert_eq!(paths(&session)[2], "Scripts/orb-player.rhai");
        session.set_script_enabled(id, 1, false).unwrap();
        assert!(!session.project().scripts_of(id)[1].enabled);
        session.remove_script(id, 0).unwrap();
        assert_eq!(paths(&session).len(), 2);
        assert!(session.remove_script(id, 5).is_err());
        // Undo brings the removed component back.
        session.undo().unwrap();
        assert_eq!(paths(&session).len(), 3);
        session.set_script(id, None).unwrap();
        assert!(session.project().scripts_of(id).is_empty());
        assert!(add_reason(&session, id).is_none());
    }

    #[test]
    fn a_script_on_the_camera_moves_what_play_shows() {
        let root = std::env::temp_dir().join(format!("axiom-eye-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::write(
            root.join("Scripts/Orbit.rhai"),
            "fn update(ctx) { ctx.x += 6.0 * ctx.dt; ctx.fov = 40.0; }",
        )
        .unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let request = crate::object_catalog::AddRequest {
            parent: None,
            generation: session.document_generation(),
        };
        let eye = session
            .add_object(request, crate::object_catalog::ObjectType::Camera)
            .unwrap();
        attach(&mut session, eye, "Scripts/Orbit.rhai".into()).unwrap();
        let mut runtime = session.project().start_portable_game(&root).unwrap();
        let before = runtime.game().node_position(eye).unwrap()[0];
        for _ in 0..60 {
            runtime.advance(1.0 / 60.0).unwrap();
        }
        let game = runtime.game();
        let after = game.node_position(eye).unwrap()[0];
        assert!((after - before - 6.0).abs() < 0.3, "{before} → {after}");
        assert_eq!(game.look(eye).unwrap().camera.unwrap().fov, 40.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn public_fields_are_checked_and_object_references_stored_by_id() {
        let root = std::env::temp_dir().join(format!("axiom-fields-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::write(
            root.join("Scripts/f.rhai"),
            "fn fields() { #{ speed: 1.0, target: object(), mode: choice(\"a\", [\"a\", \"b\"]) } }\nfn update(ctx) { ctx }\n",
        )
        .unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let id = session.add_cube().unwrap();
        let other = session.add_cube().unwrap();
        session.add_script(id, "Scripts/f.rhai".into()).unwrap();
        session
            .set_script_field(id, 0, "speed", Some(serde_json::json!(2.5)))
            .unwrap();
        session
            .set_script_field(id, 0, "target", Some(serde_json::json!(other)))
            .unwrap();
        let fields = &session.project().scripts_of(id)[0].fields;
        assert_eq!(fields["speed"], serde_json::json!(2.5));
        assert_eq!(fields["target"], serde_json::json!({ "id": other }));
        for (name, value) in [
            ("speed", serde_json::json!("fast")),
            ("mode", serde_json::json!("c")),
            ("target", serde_json::json!(999_999)),
            ("missing", serde_json::json!(1)),
        ] {
            assert!(
                session.set_script_field(id, 0, name, Some(value)).is_err(),
                "{name}"
            );
        }
        session.set_script_field(id, 0, "speed", None).unwrap();
        assert!(!session.project().scripts_of(id)[0]
            .fields
            .contains_key("speed"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
