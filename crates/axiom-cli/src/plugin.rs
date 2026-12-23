//! `axiom plugin ...`: scaffold, build, check, list and approve WASM plugins.
use crate::CliResult;
use axiom_wasm::{LoadOptions, Manifest, MANIFEST_FILE};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const USAGE: &str = "usage: axiom plugin new <crate-dir> <id> | axiom plugin build <crate-dir> [<plugins-dir>] | axiom plugin build-all [<plugins-workspace>] | axiom plugin check <plugin-dir> | axiom plugin list [<plugins-dir>] | axiom plugin approve <plugins-dir> <id>";

pub fn run(args: &[String]) -> CliResult<Value> {
    match args {
        [mode, dir, id] if mode == "new" => scaffold(Path::new(dir), id),
        [mode, dir] if mode == "build" => build(Path::new(dir), Path::new("plugins")),
        [mode, dir, plugins] if mode == "build" => build(Path::new(dir), Path::new(plugins)),
        [mode] if mode == "build-all" => build_all(Path::new("plugins")),
        [mode, dir] if mode == "build-all" => build_all(Path::new(dir)),
        [mode, dir] if mode == "check" => check(Path::new(dir)),
        [mode] if mode == "list" => list(Path::new("plugins")),
        [mode, dir] if mode == "list" => list(Path::new(dir)),
        [mode, dir, id] if mode == "approve" => approve(Path::new(dir), id),
        _ => Err(USAGE.into()),
    }
}

/// Load plugins into an engine for serve/inspect/call/agent. Diagnostics go
/// to stderr so stdout stays machine-readable.
pub fn install(engine: &mut axiom::Engine, dir: &Path) -> CliResult<()> {
    let report = axiom_wasm::load(engine, options(dir))?;
    for plugin in &report.plugins {
        if let Some(reason) = &plugin.reason {
            eprintln!(
                "{}",
                json!({"plugin": plugin.id, "state": plugin.state, "reason": reason})
            );
        }
    }
    Ok(())
}

/// Contracts are searched in `<plugins>/contracts`, `<plugins>/../contracts`
/// and `./contracts` (the engine repository's published contracts).
fn options(dir: &Path) -> LoadOptions {
    let mut options = LoadOptions::new(dir).verify_with(crate::engine);
    options.contract_dirs.push(PathBuf::from("contracts"));
    options
}

fn contract_dirs(plugin_dir: &Path) -> Vec<PathBuf> {
    options(plugin_dir.parent().unwrap_or(Path::new("."))).contract_dirs
}

fn check(dir: &Path) -> CliResult<Value> {
    Ok(axiom_wasm::check(dir, contract_dirs(dir), crate::engine)?)
}

fn list(dir: &Path) -> CliResult<Value> {
    let mut engine = crate::engine()?;
    let report = axiom_wasm::load(&mut engine, options(dir))?;
    Ok(serde_json::to_value(report.plugins)?)
}

pub(crate) fn cargo_metadata(dir: &Path) -> CliResult<(PathBuf, String)> {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(dir)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err("cargo metadata failed".into());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let target = metadata["target_directory"]
        .as_str()
        .ok_or("cargo metadata has no target_directory")?;
    let manifest = std::fs::canonicalize(dir.join("Cargo.toml"))?;
    let package = metadata["packages"]
        .as_array()
        .and_then(|packages| {
            packages.iter().find(|package| {
                package["manifest_path"]
                    .as_str()
                    .and_then(|path| std::fs::canonicalize(path).ok())
                    .is_some_and(|path| path == manifest)
            })
        })
        .ok_or("no package in this directory")?;
    let library = package["targets"]
        .as_array()
        .and_then(|targets| {
            targets.iter().find(|target| {
                target["crate_types"]
                    .as_array()
                    .is_some_and(|types| types.iter().any(|kind| kind == "cdylib"))
            })
        })
        .and_then(|target| target["name"].as_str())
        .ok_or("the crate needs [lib] crate-type = [\"cdylib\"]")?;
    Ok((PathBuf::from(target), library.replace('-', "_")))
}

fn approve(dir: &Path, id: &str) -> CliResult<Value> {
    if !dir.is_dir() {
        return Err(format!(
            "plugin directory {} does not exist; install a plugin first with `axiom plugin build <crate-dir> {}`",
            dir.display(),
            dir.display()
        )
        .into());
    }
    match axiom_wasm::approve(dir, id) {
        Ok(capabilities) => Ok(json!({"approved": id, "capabilities": capabilities})),
        Err(error) => Err(format!(
            "{error}; installed plugins: [{}]",
            installed_ids(dir).join(", ")
        )
        .into()),
    }
}

fn installed_ids(dir: &Path) -> Vec<String> {
    axiom_wasm::discover(dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(_, manifest)| manifest.ok().map(|manifest| manifest.id))
        .collect()
}

/// Missing-target message, checked before cargo so the failure is explicit.
/// `rustup` runs in the crate directory, so a pinned rust-toolchain.toml
/// (Axiom pins one) selects the toolchain that needs the target.
pub(crate) fn check_wasm_target(dir: &Path) -> CliResult<()> {
    let Ok(output) = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .current_dir(dir)
        .stderr(Stdio::null())
        .output()
    else {
        return Ok(()); // No rustup: let cargo report the problem.
    };
    let installed = String::from_utf8_lossy(&output.stdout);
    if output.status.success()
        && !installed
            .lines()
            .any(|line| line.trim() == "wasm32-unknown-unknown")
    {
        let toolchain = Command::new("rustup")
            .args(["show", "active-toolchain"])
            .current_dir(dir)
            .stderr(Stdio::null())
            .output()
            .ok()
            .and_then(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .next()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "the active toolchain".into());
        return Err(format!(
            "the wasm32-unknown-unknown target is not installed for {toolchain}; run once: rustup target add wasm32-unknown-unknown --toolchain {toolchain}"
        )
        .into());
    }
    Ok(())
}

/// Build a plugin crate for wasm32 and install it into the plugins directory.
fn build(dir: &Path, plugins: &Path) -> CliResult<Value> {
    let manifest = Manifest::load(&dir.join(MANIFEST_FILE))?;
    check_wasm_target(dir)?;
    let status = Command::new("cargo")
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--lib",
        ])
        .current_dir(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        return Err(
            "cargo build failed (install the target with `rustup target add wasm32-unknown-unknown`)"
                .into(),
        );
    }
    let (target, library) = cargo_metadata(dir)?;
    let wasm = target
        .join("wasm32-unknown-unknown/release")
        .join(format!("{library}.wasm"));
    let destination = plugins.join(&manifest.id);
    std::fs::create_dir_all(&destination)?;
    std::fs::copy(&wasm, destination.join(&manifest.module))?;
    // A crate that lives in its install directory keeps its own manifest.
    if std::fs::canonicalize(&destination)? != std::fs::canonicalize(dir)? {
        std::fs::copy(dir.join(MANIFEST_FILE), destination.join(MANIFEST_FILE))?;
    }
    let bytes = std::fs::metadata(destination.join(&manifest.module))?.len();
    let mut result = json!({
        "built": manifest.id,
        "installed": destination.display().to_string(),
        "bytes": bytes,
    });
    let unapproved = axiom_wasm::HostConfig::load(plugins)?.unapproved(&manifest);
    if !unapproved.is_empty() {
        result["needs_approval"] = json!(unapproved);
        result["next"] = json!(format!(
            "axiom plugin approve {} {}",
            plugins.display(),
            manifest.id
        ));
    }
    Ok(result)
}

/// Build a plugin workspace once and install every member's module next to
/// its manifest (the editor loads `plugins/` directly).
fn build_all(workspace: &Path) -> CliResult<Value> {
    if !workspace.join("Cargo.toml").is_file() {
        return Err(format!("{} has no Cargo.toml workspace", workspace.display()).into());
    }
    check_wasm_target(workspace)?;
    let status = Command::new("cargo")
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-unknown-unknown",
            "--workspace",
            "--lib",
        ])
        .current_dir(workspace)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()?;
    if !status.success() {
        return Err("cargo build failed".into());
    }
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(workspace)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err("cargo metadata failed".into());
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)?;
    let target = PathBuf::from(
        metadata["target_directory"]
            .as_str()
            .ok_or("cargo metadata has no target_directory")?,
    );
    let config = axiom_wasm::HostConfig::load(workspace)?;
    let mut built = Vec::new();
    for package in metadata["packages"].as_array().into_iter().flatten() {
        let Some(dir) = package["manifest_path"]
            .as_str()
            .and_then(|path| Path::new(path).parent())
        else {
            continue;
        };
        if !dir.join(MANIFEST_FILE).is_file() {
            continue;
        }
        let Some(library) = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|target| {
                target["crate_types"]
                    .as_array()
                    .is_some_and(|types| types.iter().any(|kind| kind == "cdylib"))
                    .then(|| target["name"].as_str())
                    .flatten()
            })
        else {
            continue;
        };
        let manifest = Manifest::load(&dir.join(MANIFEST_FILE))?;
        let wasm = target
            .join("wasm32-unknown-unknown/release")
            .join(format!("{}.wasm", library.replace('-', "_")));
        std::fs::copy(&wasm, dir.join(&manifest.module))?;
        built.push(json!({
            "id": manifest.id,
            "dir": dir.display().to_string(),
            "needs_approval": config.unapproved(&manifest),
        }));
    }
    Ok(json!({ "built": built }))
}

/// A crate of the engine, when this runs inside its source tree.
pub(crate) fn find_crate(name: &str) -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join("crates").join(name);
        if candidate.join("Cargo.toml").is_file() {
            return std::fs::canonicalize(candidate).ok();
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn scaffold(dir: &Path, id: &str) -> CliResult<Value> {
    let manifest = Manifest::parse(&json!({"abi": 1, "id": id, "version": "0.1.0"}).to_string())?;
    if dir.exists() && std::fs::read_dir(dir)?.next().is_some() {
        return Err(format!("{} is not empty", dir.display()).into());
    }
    let workspace = dir
        .parent()
        .map(|parent| parent.join("Cargo.toml"))
        .filter(|path| {
            std::fs::read_to_string(path).is_ok_and(|text| text.contains("[workspace]"))
        });
    std::fs::create_dir_all(dir.join("src"))?;
    let package = format!(
        r#"[package]
name = "{id}"
version = "0.1.0"
edition = "2021"
publish = false

[lib]
crate-type = ["cdylib", "rlib"]
"#
    );
    let cargo_toml = match &workspace {
        // A member of the plugin workspace shares its SDK path and profile.
        Some(_) => format!("{package}\n[dependencies]\naxiom-plugin-sdk.workspace = true\n"),
        None => {
            let sdk = match find_crate("axiom-plugin-sdk") {
                Some(path) => format!("{{ path = {:?} }}", path.display().to_string()),
                None => "{ git = \"https://github.com/IceRain3/axiom\" }".into(),
            };
            format!(
                r#"{package}
[dependencies]
axiom-plugin-sdk = {sdk}

# Standalone: not part of any enclosing workspace.
[workspace]

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
panic = "abort"
strip = true
"#
            )
        }
    };
    std::fs::write(dir.join("Cargo.toml"), cargo_toml)?;
    if let Some(path) = &workspace {
        add_member(path, dir)?;
    }
    std::fs::write(
        dir.join(MANIFEST_FILE),
        serde_json::to_string_pretty(&json!({
            "abi": 1,
            "id": manifest.id,
            "name": id,
            "version": "0.1.0",
            "description": "",
            "module": "plugin.wasm",
            "capabilities": [],
        }))? + "\n",
    )?;
    std::fs::write(dir.join(".gitignore"), "/target\n")?;
    std::fs::write(
        dir.join("src/lib.rs"),
        r#"use axiom_plugin_sdk::prelude::*;

#[derive(Default)]
struct MyPlugin {
    greeted: u32,
}

impl Plugin for MyPlugin {
    fn describe() -> Description {
        Description::new()
            .command(
                Command::write("greet")
                    .describe("Return a greeting for {\"name\": string}.")
                    .input(json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]})),
            )
            .command(Command::read("count").describe("How many greetings were sent."))
    }

    fn invoke(&mut self, name: &str, input: Value) -> PluginResult {
        match name {
            "greet" => {
                let who = input["name"]
                    .as_str()
                    .ok_or_else(|| PluginError::invalid("expected {\"name\": string}"))?;
                self.greeted += 1;
                Ok(json!(format!("Hello, {who}!")))
            }
            "count" => Ok(json!(self.greeted)),
            _ => Err(PluginError::unknown_command(name)),
        }
    }
}

axiom_plugin!(MyPlugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greets() {
        let mut plugin = MyPlugin::default();
        assert_eq!(plugin.invoke("greet", json!({"name": "Axiom"})).unwrap(), json!("Hello, Axiom!"));
        assert_eq!(plugin.invoke("count", Value::Null).unwrap(), json!(1));
    }
}
"#,
    )?;
    let next = match &workspace {
        Some(path) => format!(
            "axiom plugin build-all {}",
            path.parent().unwrap_or(Path::new(".")).display()
        ),
        None => format!("axiom plugin build {} plugins", dir.display()),
    };
    Ok(json!({
        "created": dir.display().to_string(),
        "id": id,
        "workspace_member": workspace.is_some(),
        "next": next,
    }))
}

/// Append the new crate to `members = [...]` of the plugin workspace.
fn add_member(workspace: &Path, dir: &Path) -> CliResult<()> {
    let name = dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("plugin directory needs a UTF-8 name")?;
    let text = std::fs::read_to_string(workspace)?;
    let start = text
        .find("members")
        .and_then(|members| text[members..].find('[').map(|open| members + open))
        .ok_or("workspace Cargo.toml has no members list")?;
    let end = text[start..]
        .find(']')
        .map(|close| start + close)
        .ok_or("unterminated members list")?;
    let list = &text[start + 1..end];
    if list.contains(&format!("\"{name}\"")) {
        return Ok(());
    }
    let trimmed = list.trim_end();
    let separator = if trimmed.trim().is_empty() || trimmed.ends_with(',') {
        ""
    } else {
        ","
    };
    let updated = format!(
        "{}{}{separator}\n    \"{name}\",\n{}",
        &text[..start + 1],
        trimmed,
        &text[end..]
    );
    std::fs::write(workspace, updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_plugins_join_an_existing_workspace() {
        let root = std::env::temp_dir().join(format!("axiom-scaffold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\n    \"a\",\n]\n",
        )
        .unwrap();
        let result = scaffold(&root.join("my_tool"), "my_tool").unwrap();
        assert_eq!(result["workspace_member"], true);
        let workspace = std::fs::read_to_string(root.join("Cargo.toml")).unwrap();
        assert!(
            workspace.contains("\"a\",") && workspace.contains("\"my_tool\","),
            "{workspace}"
        );
        let manifest = std::fs::read_to_string(root.join("my_tool/Cargo.toml")).unwrap();
        assert!(manifest.contains("axiom-plugin-sdk.workspace = true"));
        assert!(!manifest.contains("[workspace]"));
        assert!(root.join("my_tool/axiom-plugin.json").is_file());
        // Adding again is a no-op; a non-empty directory is refused.
        add_member(&root.join("Cargo.toml"), &root.join("my_tool")).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            workspace
        );
        assert!(scaffold(&root.join("my_tool"), "my_tool").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
