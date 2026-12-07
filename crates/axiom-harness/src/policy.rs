use axiom_core::{CommandAccess, Engine, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) const MAX_ACTION_BYTES: usize = 16_384;
pub(crate) const MAX_OBSERVATION_BYTES: usize = 16_384;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub command: String,
    pub input: Value,
    #[serde(default)]
    pub pointer: String,
    pub expected: Value,
}

/// Chosen by the trusted host, not by the model. An empty allowlist denies all calls.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub task: String,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default = "default_turns")]
    pub max_turns: usize,
    #[serde(default)]
    pub checks: Vec<Check>,
}

fn default_turns() -> usize {
    16
}

impl Config {
    pub(crate) fn permits(&self, command: &str) -> bool {
        self.allow.iter().any(|name| name == command)
    }

    pub(crate) fn validate(&self, engine: &Engine) -> Result<()> {
        if self.task.trim().is_empty() || self.task.len() > 8192 {
            return Err(Error("task must contain 1..=8192 bytes".into()));
        }
        if !(1..=128).contains(&self.max_turns) {
            return Err(Error("max_turns must be in 1..=128".into()));
        }
        if self.allow.len() > 128 || self.checks.len() > 8 {
            return Err(Error("allowlist or check limit exceeded".into()));
        }

        let info = engine.inspect();
        let mut seen = BTreeSet::new();
        for name in &self.allow {
            if !seen.insert(name) || !info.commands.iter().any(|entry| &entry.name == name) {
                return Err(Error(format!(
                    "unknown or duplicate allowed command: {name}"
                )));
            }
        }
        for check in &self.checks {
            if !self.permits(&check.command) {
                return Err(Error("verification command is not allowed".into()));
            }
            if engine.describe(&check.command)?.access != CommandAccess::Read {
                return Err(Error("verification requires a read command".into()));
            }
            if !check.pointer.is_empty() && !check.pointer.starts_with('/') {
                return Err(Error("verification pointer must be a JSON Pointer".into()));
            }
            let bytes = serde_json::to_vec(check).map_err(|error| Error(error.to_string()))?;
            if bytes.len() > MAX_ACTION_BYTES {
                return Err(Error("verification check exceeds byte limit".into()));
            }
        }
        Ok(())
    }
}
