//! `axiom module`: game modules in WebAssembly, written in Rust.
use crate::plugin::{cargo_metadata, check_wasm_target, find_crate};
use crate::CliResult;
use serde_json::{json, Value};
use std::path::Path;
use std::process::{Command, Stdio};

pub const USAGE: &str =
    "usage: axiom module new <crate-dir> | axiom module build <crate-dir> <project>/Modules";

pub fn run(args: &[String]) -> CliResult<Value> {
    match args {
        [mode, dir] if mode == "new" => new(Path::new(dir)),
        [mode, dir, to] if mode == "build" => build(Path::new(dir), Path::new(to)),
        _ => Err(USAGE.into()),
    }
}

fn new(dir: &Path) -> CliResult<Value> {
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| {
            name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
        .ok_or("name the folder with small letters, digits and _, for example terrain")?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        return Err(format!("{} is not empty", dir.display()).into());
    }
    let sdk = match find_crate("axiom-module-sdk") {
        Some(path) => format!("{{ path = {:?} }}", path.display().to_string()),
        None => "{ git = \"https://github.com/IceRain3/axiom\" }".into(),
    };
    std::fs::create_dir_all(dir.join("src"))?;
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
publish = false

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
axiom-module-sdk = {sdk}

# Not part of any enclosing workspace.
[workspace]

[profile.release]
opt-level = 3
lto = true
codegen-units = 1
panic = "abort"
strip = true
"#
        ),
    )?;
    std::fs::write(dir.join(".gitignore"), "/target\n")?;
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"use axiom_module_sdk::Floats;

/// In a script:
/// `ctx.get_module("Modules/NAME.wasm").run("smooth", [list, 0.5])`
#[no_mangle]
pub extern "C" fn smooth(list: Floats, by: f32) {
    let mut values = list.to_vec();
    smooth_values(&mut values, by);
    list.write(0, &values);
}

fn smooth_values(values: &mut [f32], by: f32) {
    for at in 1..values.len() {
        values[at] += (values[at - 1] - values[at]) * by;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn values_come_nearer() {
        let mut values = [0.0, 1.0];
        super::smooth_values(&mut values, 0.5);
        assert_eq!(values, [0.0, 0.5]);
    }
}
"#
        .replace("NAME", name),
    )?;
    Ok(json!({
        "created": dir.display().to_string(),
        "next": format!("axiom module build {} <project>/Modules", dir.display()),
    }))
}

fn build(dir: &Path, to: &Path) -> CliResult<Value> {
    check_wasm_target(dir)?;
    let status = Command::new("cargo")
        .args(["build", "--release", "--lib"])
        .args(["--target", "wasm32-unknown-unknown"])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        return Err("cargo build failed".into());
    }
    let (target, library) = cargo_metadata(dir)?;
    let file = format!("{library}.wasm");
    let built = target.join("wasm32-unknown-unknown/release").join(&file);
    std::fs::create_dir_all(to)?;
    let installed = to.join(&file);
    std::fs::copy(&built, &installed)?;
    Ok(json!({
        "built": library,
        "installed": installed.display().to_string(),
        "bytes": std::fs::metadata(&installed)?.len(),
    }))
}
