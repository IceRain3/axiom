//! Role contracts: the command set a role provider must expose and
//! behavioural test cases it must pass before it replaces anything.
use crate::runtime::Description;
use axiom_core::{CommandAccess, Engine, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ContractCommand {
    /// Name relative to the role namespace.
    pub name: String,
    pub access: CommandAccess,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    /// Whether the step must succeed (default) or fail.
    #[serde(default = "yes")]
    pub ok: bool,
    /// JSON Pointer -> exact expected value in the result.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub equals: BTreeMap<String, Value>,
    /// Substring the error message must contain (only with ok: false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_contains: Option<String>,
}

fn yes() -> bool {
    true
}

/// A step without `expect` must succeed.
impl Default for Expect {
    fn default() -> Self {
        Self {
            ok: true,
            equals: BTreeMap::new(),
            error_contains: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_without_expect_must_succeed() {
        let step: Step = serde_json::from_str(r#"{"command": "ping"}"#).unwrap();
        assert!(step.expect.ok);
        let step: Step =
            serde_json::from_str(r#"{"command": "ping", "expect": {"ok": false}}"#).unwrap();
        assert!(!step.expect.ok);
        let step: Step = serde_json::from_str(r#"{"command": "ping", "expect": {}}"#).unwrap();
        assert!(step.expect.ok);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Relative names target the role namespace; "ns.cmd" targets any plugin.
    pub command: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub expect: Expect,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ContractTest {
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub role: String,
    pub revision: u32,
    #[serde(default)]
    pub description: String,
    pub commands: Vec<ContractCommand>,
    #[serde(default)]
    pub tests: Vec<ContractTest>,
}

/// File name of a role contract: `<role>.v<revision>.json`.
pub fn contract_file(role: &str, revision: u32) -> String {
    format!("{role}.v{revision}.json")
}

impl Contract {
    pub fn parse(text: &str) -> Result<Self> {
        let contract: Self = serde_json::from_str(text)
            .map_err(|error| Error(format!("invalid contract: {error}")))?;
        if !crate::manifest::valid_identifier(&contract.role) || contract.revision == 0 {
            return Err(Error("contract role or revision is invalid".into()));
        }
        Ok(contract)
    }

    /// Find `<role>.v<revision>.json` in the given directories (first wins).
    pub fn find(dirs: &[PathBuf], role: &str, revision: u32) -> Result<Self> {
        let name = contract_file(role, revision);
        for dir in dirs {
            let path = dir.join(&name);
            if path.is_file() {
                let text = std::fs::read_to_string(&path)
                    .map_err(|error| Error(format!("cannot read {}: {error}", path.display())))?;
                let contract = Self::parse(&text)?;
                if contract.role != role || contract.revision != revision {
                    return Err(Error(format!(
                        "{} declares a different role",
                        path.display()
                    )));
                }
                return Ok(contract);
            }
        }
        Err(Error(format!(
            "no contract {name} for role {role} revision {revision}; roles need a published contract"
        )))
    }

    /// Structural check: every contract command exists with the same access.
    pub fn check_commands(&self, description: &Description) -> Result<()> {
        let mut problems = Vec::new();
        for required in &self.commands {
            match description
                .commands
                .iter()
                .find(|command| command.name == required.name)
            {
                None => problems.push(format!("missing command {}", required.name)),
                Some(command) if command.access != required.access => problems.push(format!(
                    "command {} must be {:?}, found {:?}",
                    required.name, required.access, command.access
                )),
                Some(_) => {}
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error(format!(
                "contract {} v{} not satisfied: {}",
                self.role,
                self.revision,
                problems.join("; ")
            )))
        }
    }

    /// Run behavioural tests against an engine that contains the provider.
    /// Each test gets a fresh engine from `fresh`.
    pub fn run_tests(&self, mut fresh: impl FnMut() -> Result<Engine>) -> Result<usize> {
        for test in &self.tests {
            let mut engine = fresh()?;
            for (index, step) in test.steps.iter().enumerate() {
                let command = if step.command.contains('.') {
                    step.command.clone()
                } else {
                    format!("{}.{}", self.role, step.command)
                };
                let fail = |message: String| {
                    Error(format!(
                        "contract test {:?} step {} ({command}): {message}",
                        test.name,
                        index + 1
                    ))
                };
                match (engine.invoke(&command, step.input.clone()), step.expect.ok) {
                    (Ok(value), true) => {
                        for (pointer, expected) in &step.expect.equals {
                            let actual = value.pointer(pointer);
                            if actual != Some(expected) {
                                return Err(fail(format!(
                                    "{pointer} expected {expected}, got {}",
                                    actual.map_or("nothing".into(), Value::to_string)
                                )));
                            }
                        }
                    }
                    (Ok(value), false) => {
                        return Err(fail(format!("expected an error, got {value}")))
                    }
                    (Err(error), true) => return Err(fail(error.0)),
                    (Err(error), false) => {
                        if let Some(needle) = &step.expect.error_contains {
                            if !error.0.contains(needle.as_str()) {
                                return Err(fail(format!(
                                    "error {:?} does not contain {needle:?}",
                                    error.0
                                )));
                            }
                        }
                    }
                }
            }
        }
        Ok(self.tests.len())
    }
}

/// Default contract directory next to a plugin directory: `<plugins>/../contracts`.
pub fn default_contract_dirs(plugins: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![plugins.join("contracts")];
    if let Some(parent) = plugins.parent() {
        dirs.push(parent.join("contracts"));
    }
    dirs
}
