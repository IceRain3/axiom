//! Plugin manifest (`axiom-plugin.json`) and capability allowlists.
use axiom_core::{CommandAccess, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

/// File name of a plugin manifest inside its directory.
pub const MANIFEST_FILE: &str = "axiom-plugin.json";
/// Guest ABI revision implemented by this host.
pub const ABI_VERSION: u32 = 1;
/// Default fuel granted to each entry call into a plugin.
pub const DEFAULT_FUEL: u64 = 200_000_000;
/// Upper bound a manifest may request per entry call.
pub const MAX_FUEL: u64 = 5_000_000_000;
/// Default linear memory ceiling.
pub const DEFAULT_MEMORY_MB: u32 = 64;
/// Upper bound a manifest may request for linear memory.
pub const MAX_MEMORY_MB: u32 = 1024;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoleRef {
    /// Stable role namespace, also used as the command namespace.
    pub name: String,
    /// Exact contract revision implemented.
    pub revision: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Instruction fuel per entry call (command, hook or state transfer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuel: Option<u64>,
    /// Maximum linear memory in MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Guest ABI revision; must equal ABI_VERSION.
    pub abi: u32,
    /// Implementation identity, unique per plugin directory set.
    pub id: String,
    /// Semantic version "major.minor.patch".
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Module file name inside the plugin directory.
    #[serde(default = "default_module")]
    pub module: String,
    /// Optional role contract this plugin implements. Without a role, the
    /// plugin is an extension and its commands use `id` as namespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<RoleRef>,
    /// Plugin namespaces (native or WASM) that must be present first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Allowlist: "observe:<pattern>", "call:<pattern>" or "data".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub limits: Limits,
    /// Version of the plugin's persistent data block.
    #[serde(default = "one")]
    pub data_schema: u32,
}

fn default_module() -> String {
    "plugin.wasm".into()
}

fn one() -> u32 {
    1
}

pub(crate) fn valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self> {
        let size = std::fs::metadata(path)
            .map_err(|error| Error(format!("cannot read {}: {error}", path.display())))?
            .len();
        if size > MAX_MANIFEST_BYTES {
            return Err(Error(format!(
                "manifest exceeds {MAX_MANIFEST_BYTES} bytes"
            )));
        }
        let text = std::fs::read_to_string(path)
            .map_err(|error| Error(format!("cannot read {}: {error}", path.display())))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self = serde_json::from_str(text)
            .map_err(|error| Error(format!("invalid manifest: {error}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<()> {
        if self.abi != ABI_VERSION {
            return Err(Error(format!(
                "unsupported plugin abi {}; this host implements abi {ABI_VERSION}",
                self.abi
            )));
        }
        if !valid_identifier(&self.id) {
            return Err(Error(
                "id must be 1-64 lowercase letters, digits or underscores".into(),
            ));
        }
        parse_version(&self.version)?;
        if self.name.len() > 128 || self.description.len() > 1024 {
            return Err(Error("name or description too long".into()));
        }
        if self.module.is_empty()
            || self.module.len() > 128
            || !self.module.ends_with(".wasm")
            || self.module.contains(['/', '\\'])
            || self.module.starts_with('.')
        {
            return Err(Error(
                "module must be a plain *.wasm file name inside the plugin directory".into(),
            ));
        }
        if let Some(role) = &self.role {
            if !valid_identifier(&role.name) || role.revision == 0 {
                return Err(Error("invalid role name or revision".into()));
            }
        }
        let namespace = self.namespace();
        let mut seen = BTreeSet::new();
        for requirement in &self.requires {
            if !valid_identifier(requirement) || requirement == namespace {
                return Err(Error(format!("invalid requirement: {requirement}")));
            }
            if !seen.insert(requirement) {
                return Err(Error(format!("duplicate requirement: {requirement}")));
            }
        }
        if self.requires.len() > 32 || self.capabilities.len() > 64 {
            return Err(Error("too many requirements or capabilities".into()));
        }
        Capabilities::parse(&self.capabilities)?;
        if self
            .limits
            .fuel
            .is_some_and(|fuel| fuel == 0 || fuel > MAX_FUEL)
        {
            return Err(Error(format!("limits.fuel must be 1..={MAX_FUEL}")));
        }
        if self
            .limits
            .memory_mb
            .is_some_and(|mb| mb == 0 || mb > MAX_MEMORY_MB)
        {
            return Err(Error(format!(
                "limits.memory_mb must be 1..={MAX_MEMORY_MB}"
            )));
        }
        if self.data_schema == 0 {
            return Err(Error("data_schema must be positive".into()));
        }
        Ok(())
    }

    /// Command namespace: the role name for role providers, otherwise the id.
    pub fn namespace(&self) -> &str {
        self.role
            .as_ref()
            .map(|role| role.name.as_str())
            .unwrap_or(&self.id)
    }

    pub fn fuel(&self) -> u64 {
        self.limits.fuel.unwrap_or(DEFAULT_FUEL)
    }

    pub fn memory_bytes(&self) -> usize {
        self.limits.memory_mb.unwrap_or(DEFAULT_MEMORY_MB) as usize * 1024 * 1024
    }

    /// Positive u32 for native role metadata: major*1e6 + minor*1e3 + patch + 1.
    pub fn implementation_version(&self) -> u32 {
        let (major, minor, patch) = parse_version(&self.version).unwrap_or((0, 0, 0));
        major * 1_000_000 + minor * 1_000 + patch + 1
    }
}

fn parse_version(version: &str) -> Result<(u32, u32, u32)> {
    let parts: Vec<_> = version.split('.').collect();
    let invalid = || {
        Error(format!(
            "version must be major.minor.patch, got {version:?}"
        ))
    };
    if parts.len() != 3 {
        return Err(invalid());
    }
    let mut numbers = [0u32; 3];
    for (number, part) in numbers.iter_mut().zip(parts) {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        *number = part.parse().map_err(|_| invalid())?;
    }
    Ok((numbers[0], numbers[1], numbers[2]))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    Any,
    Namespace(String),
    Exact(String),
}

impl Pattern {
    fn parse(text: &str) -> Result<Self> {
        if text == "*" {
            return Ok(Self::Any);
        }
        if let Some(namespace) = text.strip_suffix(".*") {
            if valid_identifier(namespace) {
                return Ok(Self::Namespace(namespace.into()));
            }
        } else if let Some((namespace, command)) = text.split_once('.') {
            if valid_identifier(namespace) && valid_identifier(command) {
                return Ok(Self::Exact(text.into()));
            }
        }
        Err(Error(format!(
            "invalid command pattern {text:?}; use \"ns.command\", \"ns.*\" or \"*\""
        )))
    }

    fn matches(&self, command: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Namespace(namespace) => command
                .strip_prefix(namespace.as_str())
                .is_some_and(|rest| rest.starts_with('.')),
            Self::Exact(exact) => exact == command,
        }
    }
}

/// Parsed capability allowlist. Everything not listed is denied.
#[derive(Debug, Clone, Default)]
pub struct Capabilities {
    observe: Vec<Pattern>,
    call: Vec<Pattern>,
    data: bool,
}

impl Capabilities {
    pub fn parse(entries: &[String]) -> Result<Self> {
        let mut capabilities = Self::default();
        let mut seen = BTreeSet::new();
        for entry in entries {
            if !seen.insert(entry) {
                return Err(Error(format!("duplicate capability: {entry}")));
            }
            if entry == "data" {
                capabilities.data = true;
            } else if let Some(pattern) = entry.strip_prefix("observe:") {
                capabilities.observe.push(Pattern::parse(pattern)?);
            } else if let Some(pattern) = entry.strip_prefix("call:") {
                capabilities.call.push(Pattern::parse(pattern)?);
            } else {
                return Err(Error(format!(
                    "unknown capability {entry:?}; use \"observe:<pattern>\", \"call:<pattern>\" or \"data\""
                )));
            }
        }
        Ok(capabilities)
    }

    /// Whether a command with the given access may be invoked.
    pub fn allows(&self, command: &str, access: CommandAccess) -> bool {
        let call = self.call.iter().any(|pattern| pattern.matches(command));
        match access {
            CommandAccess::Write => call,
            CommandAccess::Read => {
                call || self.observe.iter().any(|pattern| pattern.matches(command))
            }
        }
    }

    pub fn data(&self) -> bool {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: &str) -> String {
        format!(r#"{{"abi":1,"id":"demo","version":"0.1.0"{extra}}}"#)
    }

    #[test]
    fn parses_minimal_manifest_with_defaults() {
        let manifest = Manifest::parse(&manifest("")).unwrap();
        assert_eq!(manifest.module, "plugin.wasm");
        assert_eq!(manifest.namespace(), "demo");
        assert_eq!(manifest.fuel(), DEFAULT_FUEL);
        assert_eq!(manifest.implementation_version(), 1001);
        assert_eq!(manifest.data_schema, 1);
    }

    #[test]
    fn role_sets_namespace() {
        let manifest =
            Manifest::parse(&manifest(r#","role":{"name":"tween","revision":2}"#)).unwrap();
        assert_eq!(manifest.namespace(), "tween");
    }

    #[test]
    fn rejects_invalid_fields() {
        for extra in [
            r#","module":"../escape.wasm""#,
            r#","module":"plugin.dll""#,
            r#","requires":["demo"]"#,
            r#","requires":["a","a"]"#,
            r#","capabilities":["shell"]"#,
            r#","capabilities":["call:World.spawn"]"#,
            r#","limits":{"fuel":0}"#,
            r#","limits":{"memory_mb":4096}"#,
            r#","unknown":true"#,
        ] {
            assert!(Manifest::parse(&manifest(extra)).is_err(), "{extra}");
        }
        assert!(Manifest::parse(r#"{"abi":2,"id":"demo","version":"0.1.0"}"#).is_err());
        assert!(Manifest::parse(r#"{"abi":1,"id":"Demo","version":"0.1.0"}"#).is_err());
        assert!(Manifest::parse(r#"{"abi":1,"id":"demo","version":"1.0"}"#).is_err());
    }

    #[test]
    fn capabilities_are_an_allowlist() {
        let caps = Capabilities::parse(&[
            "observe:world.*".into(),
            "call:audio.play".into(),
            "data".into(),
        ])
        .unwrap();
        assert!(caps.allows("world.get", CommandAccess::Read));
        assert!(!caps.allows("world.spawn", CommandAccess::Write));
        assert!(!caps.allows("worldx.get", CommandAccess::Read));
        assert!(caps.allows("audio.play", CommandAccess::Write));
        assert!(!caps.allows("audio.stop", CommandAccess::Write));
        assert!(caps.data());
        assert!(!Capabilities::default().allows("core.ping", CommandAccess::Read));
        assert!(Capabilities::parse(&["data".into(), "data".into()]).is_err());
    }
}
