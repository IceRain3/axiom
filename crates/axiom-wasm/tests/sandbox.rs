//! End-to-end tests of loading, sandboxing, contracts and hot reload using
//! small hand-written guest modules (no wasm toolchain needed).
use axiom_core::{Application, Engine, Plugin, PluginContext, Result};
use axiom_wasm::{approve, load, HostConfig, LoadOptions, State};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

struct Secret;

impl Plugin for Secret {
    fn name(&self) -> &'static str {
        "test"
    }

    fn build(&self, context: &mut PluginContext) -> Result<()> {
        context.read_command("secret", "Read.", json!({}), json!({}), |_, _| {
            Ok(json!("s3cret"))
        })?;
        context.command("add", "Write.", json!({}), json!({}), |_, _| Ok(json!(1)))
    }
}

fn base() -> Result<Engine> {
    let mut engine = Engine::new();
    engine.add(Secret)?;
    Ok(engine)
}

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "axiom-wasm-{name}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("plugins")).unwrap();
    dir
}

struct Guest {
    on: &'static str,
    relay: &'static str,
    spin: bool,
    import_env: bool,
    abi: u32,
    /// Functions it has besides, all of them exported.
    more: usize,
}

impl Default for Guest {
    fn default() -> Self {
        Self {
            on: "on",
            relay: "test.secret",
            spin: true,
            import_env: false,
            abi: 1,
            more: 0,
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

impl Guest {
    fn wat(&self) -> String {
        let mut commands = vec![
            json!({"name":"flip","access":"write","description":"Toggle the flag."}),
            json!({"name":"state","access":"read","description":"Read the flag."}),
            json!({"name":"relay","access":"write"}),
            json!({"name":"bad","access":"write"}),
            json!({"name":"trap","access":"write"}),
            json!({"name":"keep","access":"write"}),
            json!({"name":"load","access":"write"}),
        ];
        if self.spin {
            commands.push(json!({"name":"spin","access":"write"}));
        }
        let strings = [
            ("DESC", json!({"commands": commands}).to_string()),
            ("ON", format!(r#"{{"ok":"{}"}}"#, self.on)),
            (
                "OFF",
                format!(
                    r#"{{"ok":"{}"}}"#,
                    self.on.replace("on", "off").replace("ON", "OFF")
                ),
            ),
            (
                "BAD",
                r#"{"error":{"code":"nope","message":"guest error"}}"#.into(),
            ),
            (
                "UNKNOWN",
                r#"{"error":{"code":"unknown","message":"no such command"}}"#.into(),
            ),
            ("RELAY", self.relay.into()),
            ("EMPTY", "{}".into()),
            ("KEEP", r#"{"n":1}"#.into()),
        ];
        let mut data = String::new();
        let mut consts = std::collections::BTreeMap::new();
        let mut offset = 1024;
        for (name, text) in &strings {
            data.push_str(&format!(
                "(data (i32.const {offset}) \"{}\")\n",
                escape(text)
            ));
            consts.insert(*name, (offset, text.len()));
            offset += text.len() + 8;
        }
        assert!(offset < 4096);
        let at = |name: &str| consts[name].0;
        let len = |name: &str| consts[name].1;
        let pack = |name: &str| {
            format!(
                "(call $pack (i32.const {}) (i32.const {}))",
                at(name),
                len(name)
            )
        };
        let more: String = (0..self.more)
            .map(|at| {
                let steps = "(local.set $x (i32.add (local.get $x) (i32.const 7)))".repeat(40);
                format!("(func (export \"more{at}\") (result i32) (local $x i32) {steps} (local.get $x))\n")
            })
            .collect();
        let key = |name: &str| name.len() * 256 + name.as_bytes()[0] as usize;
        let env = if self.import_env {
            r#"(import "env" "abort" (func $abort))"#
        } else {
            ""
        };
        format!(
            r#"(module
  (import "axiom" "call" (func $call (param i32 i32 i32 i32) (result i32)))
  (import "axiom" "result" (func $result (param i32) (result i32)))
  (import "axiom" "data_get" (func $data_get (result i32)))
  (import "axiom" "data_set" (func $data_set (param i32 i32) (result i32)))
  {env}
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 8192))
  (global $flag (mut i32) (i32.const 0))
  {data}
  (func $pack (param $p i32) (param $l i32) (result i64)
    (i64.or (i64.shl (i64.extend_i32_u (local.get $p)) (i64.const 32)) (i64.extend_i32_u (local.get $l))))
  (func (export "axiom_abi") (result i32) (i32.const {abi}))
  (func (export "axiom_alloc") (param $len i32) (result i32) (local $p i32)
    (if (i32.gt_u (i32.add (global.get $heap) (local.get $len)) (i32.const 120000))
      (then (global.set $heap (i32.const 8192))))
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $len)))
    (local.get $p))
  (func (export "axiom_describe") (result i64) {desc})
  (func $reply (param $len i32) (result i64)
    (drop (call $result (i32.const 4096)))
    (call $pack (i32.const 4096) (local.get $len)))
  (func $state (result i64)
    (if (result i64) (global.get $flag) (then {on}) (else {off})))
  (func (export "axiom_invoke") (param $np i32) (param $nl i32) (param $ip i32) (param $il i32) (result i64)
    (local $key i32)
    (local.set $key (i32.add (i32.mul (local.get $nl) (i32.const 256)) (i32.load8_u (local.get $np))))
    (if (i32.eq (local.get $key) (i32.const {k_flip})) (then
      (global.set $flag (i32.eqz (global.get $flag)))
      (return (call $state))))
    (if (i32.eq (local.get $key) (i32.const {k_state})) (then (return (call $state))))
    (if (i32.eq (local.get $key) (i32.const {k_relay})) (then
      (return (call $reply (call $call (i32.const {relay_at}) (i32.const {relay_len}) (i32.const {empty_at}) (i32.const 2))))))
    (if (i32.eq (local.get $key) (i32.const {k_bad})) (then (return {bad})))
    (if (i32.eq (local.get $key) (i32.const {k_trap})) (then unreachable))
    (if (i32.eq (local.get $key) (i32.const {k_spin})) (then (loop $forever (br $forever))))
    (if (i32.eq (local.get $key) (i32.const {k_keep})) (then
      (return (call $reply (call $data_set (i32.const {keep_at}) (i32.const {keep_len}))))))
    (if (i32.eq (local.get $key) (i32.const {k_load})) (then
      (return (call $reply (call $data_get)))))
    {unknown})
  (func (export "axiom_save_state") (result i64)
    (i32.store8 (i32.const 256) (global.get $flag))
    (call $pack (i32.const 256) (i32.const 1)))
  (func (export "axiom_load_state") (param $p i32) (param $l i32) (result i64)
    (global.set $flag (i32.load8_u (local.get $p)))
    (i64.const 0))
  (func (export "axiom_on_start") (result i64)
    (global.set $flag (i32.const 1))
    (i64.const 0))
  {more})"#,
            abi = self.abi,
            desc = pack("DESC"),
            on = pack("ON"),
            off = pack("OFF"),
            bad = pack("BAD"),
            unknown = pack("UNKNOWN"),
            relay_at = at("RELAY"),
            relay_len = len("RELAY"),
            empty_at = at("EMPTY"),
            keep_at = at("KEEP"),
            keep_len = len("KEEP"),
            k_flip = key("flip"),
            k_state = key("state"),
            k_relay = key("relay"),
            k_bad = key("bad"),
            k_trap = key("trap"),
            k_spin = key("spin"),
            k_keep = key("keep"),
            k_load = key("load"),
        )
    }

    fn write(&self, dir: &Path, manifest: Value) {
        std::fs::create_dir_all(dir).unwrap();
        let bytes = wat::parse_str(self.wat()).unwrap();
        std::fs::write(dir.join("plugin.wasm"), bytes).unwrap();
        std::fs::write(dir.join("axiom-plugin.json"), manifest.to_string()).unwrap();
    }
}

fn manifest(id: &str, extra: Value) -> Value {
    let mut manifest = json!({"abi": 1, "id": id, "version": "0.1.0"});
    if let (Value::Object(manifest), Value::Object(extra)) = (&mut manifest, extra) {
        manifest.extend(extra);
    }
    manifest
}

fn status(engine: &Engine, id: &str) -> Value {
    engine
        .observe("wasm.plugins", json!({}))
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|plugin| plugin["id"] == id)
        .cloned()
        .unwrap_or(Value::Null)
}

fn options(root: &Path) -> LoadOptions {
    LoadOptions::new(root.join("plugins"))
}

#[test]
fn loads_plugin_and_exposes_commands_like_native_ones() {
    let root = temp_dir("basic");
    Guest::default().write(&root.join("plugins/demo"), manifest("demo", json!({})));
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root)).unwrap();
    assert_eq!(report.active(), 1, "{report:?}");
    assert_eq!(engine.invoke("demo.flip", json!({})).unwrap(), json!("on"));
    assert_eq!(
        engine.observe("demo.state", json!({})).unwrap(),
        json!("on")
    );
    assert!(engine.observe("demo.flip", json!({})).is_err());
    let described = engine.describe("demo.flip").unwrap();
    assert_eq!(described.description, "Toggle the flag.");
    assert_eq!(status(&engine, "demo")["state"], "active");
    let error = engine.invoke("demo.bad", json!({})).unwrap_err();
    assert_eq!(error.0, "nope: guest error");
    // A guest error is not a fault.
    assert_eq!(engine.invoke("demo.flip", json!({})).unwrap(), json!("off"));
}

#[test]
fn capabilities_require_approval_and_are_enforced() {
    let root = temp_dir("caps");
    let dir = root.join("plugins");
    Guest::default().write(
        &dir.join("demo"),
        manifest("demo", json!({"capabilities": ["observe:test.*"]})),
    );
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root)).unwrap();
    assert_eq!(report.active(), 0);
    let reason = report.plugins[0].reason.clone().unwrap();
    assert!(reason.contains("axiom plugin approve"), "{reason}");
    assert!(engine.describe("demo.flip").is_err());

    assert_eq!(approve(&dir, "demo").unwrap(), vec!["observe:test.*"]);
    assert_eq!(HostConfig::load(&dir).unwrap().approved.len(), 1);
    let mut engine = base().unwrap();
    assert_eq!(load(&mut engine, options(&root)).unwrap().active(), 1);
    assert_eq!(
        engine.invoke("demo.relay", json!({})).unwrap(),
        json!("s3cret")
    );

    // Write access is denied with only observe permission.
    let root = temp_dir("caps-write");
    Guest {
        relay: "test.add",
        ..Guest::default()
    }
    .write(
        &root.join("plugins/demo"),
        manifest("demo", json!({"capabilities": ["observe:test.*"]})),
    );
    approve(&root.join("plugins"), "demo").unwrap();
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    let error = engine.invoke("demo.relay", json!({})).unwrap_err();
    assert!(error.0.starts_with("capability_denied"), "{}", error.0);
    assert!(error.0.contains("call:test.add"), "{}", error.0);
}

#[test]
fn reentrant_calls_are_rejected_without_deadlock() {
    let root = temp_dir("reentrant");
    Guest {
        relay: "demo.flip",
        ..Guest::default()
    }
    .write(
        &root.join("plugins/demo"),
        manifest("demo", json!({"capabilities": ["call:demo.*"]})),
    );
    approve(&root.join("plugins"), "demo").unwrap();
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    let error = engine.invoke("demo.relay", json!({})).unwrap_err();
    assert!(error.0.contains("already running"), "{}", error.0);
    assert_eq!(engine.invoke("demo.flip", json!({})).unwrap(), json!("on"));
}

#[test]
fn traps_and_fuel_exhaustion_fault_until_reload() {
    let root = temp_dir("fault");
    Guest::default().write(
        &root.join("plugins/demo"),
        manifest("demo", json!({"limits": {"fuel": 100000}})),
    );
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    let error = engine.invoke("demo.spin", json!({})).unwrap_err();
    assert!(error.0.contains("fuel exhausted"), "{}", error.0);
    assert_eq!(status(&engine, "demo")["state"], "faulted");
    let error = engine.invoke("demo.flip", json!({})).unwrap_err();
    assert!(error.0.contains("wasm.reload"), "{}", error.0);
    let reloaded = engine.invoke("wasm.reload", json!({"id": "demo"})).unwrap();
    assert_eq!(reloaded["state_transferred"], false);
    assert_eq!(status(&engine, "demo")["state"], "active");
    assert_eq!(engine.invoke("demo.flip", json!({})).unwrap(), json!("on"));
    assert!(engine
        .invoke("demo.trap", json!({}))
        .unwrap_err()
        .0
        .contains("faulted"));
}

#[test]
fn invalid_modules_are_skipped_with_reasons() {
    let root = temp_dir("invalid");
    let dir = root.join("plugins");
    Guest {
        import_env: true,
        ..Guest::default()
    }
    .write(&dir.join("imports"), manifest("imports", json!({})));
    Guest {
        abi: 7,
        ..Guest::default()
    }
    .write(&dir.join("abi"), manifest("abi", json!({})));
    Guest::default().write(&dir.join("native"), manifest("test", json!({})));
    std::fs::create_dir_all(dir.join("broken")).unwrap();
    std::fs::write(dir.join("broken/axiom-plugin.json"), "{").unwrap();
    Guest::default().write(&dir.join("ok"), manifest("ok", json!({})));
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root)).unwrap();
    let reason = |id: &str| {
        report
            .plugins
            .iter()
            .find(|plugin| plugin.id == id)
            .and_then(|plugin| plugin.reason.clone())
            .unwrap_or_default()
    };
    assert!(reason("imports").contains("forbidden import env.abort"));
    assert!(reason("abi").contains("abi 7"));
    assert!(reason("test").contains("native plugin"));
    assert!(reason("broken").contains("invalid manifest"));
    assert_eq!(report.active(), 1);
    assert_eq!(engine.invoke("ok.flip", json!({})).unwrap(), json!("on"));
    // The native plugin is untouched.
    assert_eq!(
        engine.observe("test.secret", json!({})).unwrap(),
        json!("s3cret")
    );
}

#[test]
fn hot_reload_transfers_state_and_keeps_old_version_on_failure() {
    let root = temp_dir("reload");
    let dir = root.join("plugins/demo");
    Guest::default().write(&dir, manifest("demo", json!({})));
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    assert_eq!(engine.invoke("demo.flip", json!({})).unwrap(), json!("on"));
    let unchanged = engine.invoke("wasm.reload_changed", json!({})).unwrap();
    assert_eq!(unchanged["unchanged"], 1);

    Guest {
        on: "ON",
        ..Guest::default()
    }
    .write(&dir, manifest("demo", json!({"version": "0.2.0"})));
    let result = engine.invoke("wasm.reload_changed", json!({})).unwrap();
    assert_eq!(result["reloaded"][0]["state_transferred"], true, "{result}");
    assert_eq!(result["reloaded"][0]["version"], "0.2.0");
    assert_eq!(
        engine.observe("demo.state", json!({})).unwrap(),
        json!("ON")
    );

    // Removing a command needs a restart; the running version stays.
    Guest {
        on: "v3",
        spin: false,
        ..Guest::default()
    }
    .write(&dir, manifest("demo", json!({"version": "0.3.0"})));
    let error = engine
        .invoke("wasm.reload", json!({"id": "demo"}))
        .unwrap_err();
    assert!(error.0.contains("restart required"), "{}", error.0);
    assert!(error.0.contains("spin"), "{}", error.0);
    assert_eq!(
        engine.observe("demo.state", json!({})).unwrap(),
        json!("ON")
    );

    // New capabilities need approval before a reload can use them.
    Guest::default().write(
        &dir,
        manifest("demo", json!({"capabilities": ["observe:test.*"]})),
    );
    let error = engine
        .invoke("wasm.reload", json!({"id": "demo"}))
        .unwrap_err();
    assert!(error.0.contains("approval"), "{}", error.0);
}

#[test]
fn role_contracts_gate_providers_and_selection_resolves_ambiguity() {
    let root = temp_dir("roles");
    let dir = root.join("plugins");
    std::fs::create_dir_all(root.join("contracts")).unwrap();
    std::fs::write(
        root.join("contracts/toggle.v1.json"),
        json!({
            "role": "toggle", "revision": 1,
            "commands": [{"name": "flip", "access": "write"}, {"name": "state", "access": "read"}],
            "tests": [{"name": "flip turns on", "steps": [
                {"command": "flip", "expect": {"equals": {"": "on"}}},
                {"command": "state", "expect": {"equals": {"": "on"}}},
                {"command": "bad", "expect": {"ok": false, "error_contains": "nope"}}
            ]}]
        })
        .to_string(),
    )
    .unwrap();
    let role = json!({"role": {"name": "toggle", "revision": 1}});
    Guest::default().write(&dir.join("a"), manifest("toggle_a", role.clone()));
    Guest {
        on: "ON",
        ..Guest::default()
    }
    .write(&dir.join("b"), manifest("toggle_b", role.clone()));
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root).verify_with(base)).unwrap();
    assert_eq!(report.active(), 0);
    assert!(report.plugins[0]
        .reason
        .as_ref()
        .unwrap()
        .contains("choose one"));

    let mut config = HostConfig::default();
    config.select.insert("toggle".into(), "toggle_a".into());
    config.save(&dir).unwrap();
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root).verify_with(base)).unwrap();
    assert_eq!(report.active(), 1, "{report:?}");
    assert_eq!(
        engine.invoke("toggle.flip", json!({})).unwrap(),
        json!("on")
    );

    // toggle_b fails the behavioural test ("ON" != "on").
    config.select.insert("toggle".into(), "toggle_b".into());
    config.save(&dir).unwrap();
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root).verify_with(base)).unwrap();
    assert_eq!(report.active(), 0);
    let reason = report
        .plugins
        .iter()
        .find(|plugin| plugin.id == "toggle_b")
        .and_then(|plugin| plugin.reason.clone())
        .unwrap();
    assert!(
        reason.contains("contract test \"flip turns on\""),
        "{reason}"
    );

    // A role without a published contract is refused.
    Guest::default().write(
        &dir.join("c"),
        manifest("ghost", json!({"role": {"name": "ghost", "revision": 1}})),
    );
    let report = load(&mut base().unwrap(), options(&root)).unwrap();
    let reason = report
        .plugins
        .iter()
        .find(|plugin| plugin.id == "ghost")
        .and_then(|plugin| plugin.reason.clone())
        .unwrap();
    assert!(reason.contains("no contract ghost.v1.json"), "{reason}");

    let checked = axiom_wasm::check(&dir.join("a"), vec![root.join("contracts")], base).unwrap();
    assert_eq!(checked["contract_tests_passed"], 1);
    assert!(axiom_wasm::check(&dir.join("b"), vec![root.join("contracts")], base).is_err());
}

#[test]
fn lifecycle_hooks_run_inside_application() {
    let root = temp_dir("lifecycle");
    Guest::default().write(&root.join("plugins/demo"), manifest("demo", json!({})));
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    let mut application = Application::new(engine);
    application.start().unwrap();
    application.advance(1.0 / 60.0).unwrap();
    assert_eq!(
        application
            .engine()
            .observe("demo.state", json!({}))
            .unwrap(),
        json!("on")
    );
    application.shutdown().unwrap();
}

/// A plugin that breaks down stops alone; the application goes on, and the
/// plugin can be started again.
#[test]
fn a_faulted_plugin_does_not_stop_the_application() {
    let root = temp_dir("contained");
    Guest::default().write(&root.join("plugins/demo"), manifest("demo", json!({})));
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    let mut application = Application::new(engine);
    application.start().unwrap();
    application.advance(1.0 / 60.0).unwrap();
    let engine = application.engine_mut();
    assert!(engine.invoke("demo.trap", json!({})).is_err());
    for _ in 0..3 {
        application.advance(1.0 / 60.0).unwrap();
    }
    assert_eq!(status(application.engine(), "demo")["state"], "faulted");
    let engine = application.engine_mut();
    engine
        .invoke("wasm.restart", json!({"id": "demo"}))
        .unwrap();
    application.advance(1.0 / 60.0).unwrap();
    assert_eq!(status(application.engine(), "demo")["state"], "active");
    application.shutdown().unwrap();
}

#[test]
fn plugin_data_is_scoped_persistent_and_preserved() {
    let root = temp_dir("data");
    let dir = root.join("plugins");
    Guest::default().write(
        &dir.join("demo"),
        manifest("demo", json!({"capabilities": ["data"], "data_schema": 3})),
    );
    Guest::default().write(&dir.join("nodata"), manifest("nodata", json!({})));
    approve(&dir, "demo").unwrap();
    let mut engine = base().unwrap();
    load(&mut engine, options(&root)).unwrap();
    assert_eq!(engine.invoke("demo.load", json!({})).unwrap(), Value::Null);
    assert_eq!(engine.invoke("demo.keep", json!({})).unwrap(), Value::Null);
    assert_eq!(
        engine.invoke("demo.load", json!({})).unwrap(),
        json!({"schema": 3, "value": {"n": 1}})
    );
    let error = engine.invoke("nodata.keep", json!({})).unwrap_err();
    assert!(error.0.starts_with("capability_denied"));
    let exported = engine.observe("wasm.data_export", json!({})).unwrap();
    assert_eq!(exported, json!({"demo": {"schema": 3, "value": {"n": 1}}}));

    // Blocks of absent plugins survive an import/export round trip.
    let mut imported = exported.clone();
    imported["missing_plugin"] = json!({"schema": 1, "value": [1, 2]});
    engine.invoke("wasm.data_import", imported.clone()).unwrap();
    assert_eq!(
        engine.observe("wasm.data_export", json!({})).unwrap(),
        imported
    );
    assert!(engine
        .invoke(
            "wasm.data_import",
            json!({"Bad": {"schema": 1, "value": 0}})
        )
        .is_err());
}

#[test]
fn missing_directory_and_dependencies_are_reported() {
    let root = temp_dir("deps");
    let mut engine = base().unwrap();
    assert_eq!(
        load(&mut engine, LoadOptions::new(root.join("absent")))
            .unwrap()
            .plugins
            .len(),
        0
    );
    let dir = root.join("plugins");
    Guest::default().write(&dir.join("a"), manifest("a", json!({"requires": ["b"]})));
    Guest::default().write(&dir.join("b"), manifest("b", json!({"requires": ["test"]})));
    Guest::default().write(
        &dir.join("c"),
        manifest("c", json!({"requires": ["nothing"]})),
    );
    let mut engine = base().unwrap();
    let report = load(&mut engine, options(&root)).unwrap();
    assert_eq!(report.active(), 2, "{report:?}");
    let c = report
        .plugins
        .iter()
        .find(|plugin| plugin.id == "c")
        .unwrap();
    assert_eq!(c.state, State::Skipped);
    assert!(c.reason.as_ref().unwrap().contains("nothing"));
}

/// What the process has in memory now, in bytes.
#[cfg(target_os = "linux")]
fn resident() -> usize {
    let own = std::fs::read_to_string("/proc/self/statm").unwrap();
    own.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<usize>()
        .unwrap()
        * 4096
}

/// A project that is opened restarts every plugin: that must not keep what
/// was there before, neither with the same module nor with another one.
#[cfg(target_os = "linux")]
#[test]
fn restarts_and_reloads_leave_nothing_behind() {
    let root = temp_dir("restarts");
    let plugin = root.join("plugins/demo");
    let modules = ["on", "ON"].map(|on| {
        let guest = Guest {
            on,
            more: 1000,
            ..Guest::default()
        };
        guest.write(&plugin, manifest("demo", json!({})));
        std::fs::read(plugin.join("plugin.wasm")).unwrap()
    });
    let mut engine = base().unwrap();
    assert_eq!(load(&mut engine, options(&root)).unwrap().active(), 1);
    let mut grown = |rounds: usize, change: bool| {
        for round in 0..8 + rounds {
            if round == 8 {
                engine.invoke("demo.flip", json!({})).unwrap();
            }
            if change {
                std::fs::write(plugin.join("plugin.wasm"), &modules[round % 2]).unwrap();
            }
            let done = engine.invoke("wasm.restart", json!({"id": "demo"}));
            assert_eq!(done.unwrap()["id"], "demo");
        }
        resident()
    };
    for change in [false, true] {
        let before = grown(0, change);
        let after = grown(24, change);
        let more = after.saturating_sub(before) >> 20;
        assert!(
            more < 12,
            "24 restarts keep {more} MiB, another module: {change}"
        );
    }
    assert_eq!(
        engine.observe("demo.state", json!({})).unwrap(),
        json!("ON")
    );
}
