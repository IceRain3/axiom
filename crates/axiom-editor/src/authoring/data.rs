//! Data assets (`.adata`, Unity's ScriptableObject): creating one from a
//! data script and setting its field values. Files are written whole and
//! atomically; values are checked against the script's fields.
use crate::shell::ProjectSession;
use axiom_core::{Error, Result};
use axiom_project::{DataAsset, Project};
use serde_json::{json, Value};
use std::io::Write;

fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}

/// What the asset inspector shows for a data asset: its script, the
/// script's fields and the values, or why it cannot be read.
pub fn context(session: &ProjectSession, path: &str) -> Value {
    match Project::data_values(session.root(), path) {
        Ok((asset, info, values)) => json!({
            "script": asset.script,
            "fields": info.fields,
            "values": values,
            "set": asset.fields.keys().collect::<Vec<_>>(),
        }),
        Err(error) => json!({ "error": error.0 }),
    }
}

/// Create `Data/<Script>.adata` (or `<Script> 2`, … when taken) from a
/// data script with fields; returns its path.
pub fn create(session: &mut ProjectSession, script: &str) -> Result<String> {
    let source = Project::read_script(session.root(), script)?;
    let info = axiom_game::behaviors::script_info(&source)?;
    if info.fields.is_empty() {
        return Err(Error(format!(
            "{script} declares no fields (fn fields()), so a data asset would hold nothing"
        )));
    }
    let stem = script
        .rsplit('/')
        .next()
        .unwrap_or(script)
        .trim_end_matches(".rhai");
    let root = session.root().canonicalize().map_err(io)?;
    let directory = root.join("Data");
    if !directory.exists() {
        std::fs::create_dir(&directory).map_err(io)?;
    }
    if directory.canonicalize().map_err(io)? != directory || !directory.is_dir() {
        return Err(Error(
            "Data must be a folder inside the project root".into(),
        ));
    }
    let text = serde_json::to_string_pretty(&DataAsset {
        script: script.to_owned(),
        fields: Default::default(),
    })
    .map_err(|error| Error(error.to_string()))?;
    for number in 1..1000 {
        let name = if number == 1 {
            format!("{stem}.adata")
        } else {
            format!("{stem} {number}.adata")
        };
        let file = directory.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
        {
            Ok(mut handle) => {
                handle.write_all(text.as_bytes()).map_err(io)?;
                session.files_changed();
                let relative = format!("Data/{name}");
                session.select_file(std::path::Path::new(&relative))?;
                return Ok(relative);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io(error)),
        }
    }
    Err(Error("too many data assets of this script".into()))
}

/// Set one field of a data asset (None: back to the script's default).
pub fn set_field(
    session: &mut ProjectSession,
    path: &str,
    name: &str,
    value: Option<Value>,
) -> Result<()> {
    let (mut asset, info, _) = Project::data_values(session.root(), path)?;
    let spec = info
        .fields
        .iter()
        .find(|spec| spec.name == name)
        .ok_or_else(|| Error(format!("{} has no field {name}", asset.script)))?;
    match value {
        None => {
            asset.fields.remove(name);
        }
        Some(value) => {
            if spec.kind == axiom_game::script_fields::FieldKind::Object {
                return Err(Error(
                    "data assets live outside scenes and cannot point at objects".into(),
                ));
            }
            let value = axiom_game::script_fields::check_value(spec, &value)?;
            asset.fields.insert(name.to_owned(), value);
        }
    }
    let file = Project::data_asset_file(session.root(), path)?;
    let text = serde_json::to_string_pretty(&asset).map_err(|error| Error(error.to_string()))?;
    let temporary = file.with_extension(format!("adata.{}.tmp", std::process::id()));
    let written = std::fs::write(&temporary, text.as_bytes())
        .and_then(|_| std::fs::rename(&temporary, &file))
        .map_err(io);
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written?;
    session.script_source_changed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_assets_are_created_from_scripts_and_edited() {
        let root = std::env::temp_dir().join(format!("axiom-adata-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Scripts")).unwrap();
        std::fs::write(
            root.join("Scripts/Stats.rhai"),
            "fn fields() { #{ hp: 10, kind: choice(\"orc\", [\"orc\", \"elf\"]), who: object() } }",
        )
        .unwrap();
        std::fs::write(root.join("Scripts/Empty.rhai"), "fn update(ctx) { ctx }").unwrap();
        let mut session = ProjectSession::new(&root).unwrap();
        let first = create(&mut session, "Scripts/Stats.rhai").unwrap();
        let second = create(&mut session, "Scripts/Stats.rhai").unwrap();
        assert_eq!(
            (first.as_str(), second.as_str()),
            ("Data/Stats.adata", "Data/Stats 2.adata")
        );
        assert!(create(&mut session, "Scripts/Empty.rhai").is_err());
        set_field(&mut session, &first, "hp", Some(json!(25))).unwrap();
        set_field(&mut session, &first, "kind", Some(json!("elf"))).unwrap();
        assert!(set_field(&mut session, &first, "kind", Some(json!("dwarf"))).is_err());
        assert!(set_field(&mut session, &first, "who", Some(json!(1))).is_err());
        assert!(set_field(&mut session, &first, "nope", Some(json!(1))).is_err());
        let shown = context(&session, &first);
        assert_eq!(shown["values"]["hp"], json!(25));
        assert_eq!(shown["values"]["kind"], json!("elf"));
        set_field(&mut session, &first, "hp", None).unwrap();
        assert_eq!(context(&session, &first)["values"]["hp"], json!(10));
        let _ = std::fs::remove_dir_all(&root);
    }
}
