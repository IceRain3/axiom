use crate::policy::{Config, MAX_ACTION_BYTES, MAX_OBSERVATION_BYTES};
use axiom_core::{CommandInfo, Engine, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const CONTEXT_EVENTS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Call { command: String, input: Value },
    Finish { summary: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    Verified,
    CompletedUnverified,
    BudgetExhausted,
    ModelError,
    Aborted,
}

/// Omitted observations are explicit, not truncated invalid JSON.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Observation {
    Value { value: Value },
    Omitted { bytes: usize },
    Error { message: String },
    Denied,
}

fn bounded(value: Value) -> Observation {
    match serde_json::to_vec(&value) {
        Ok(bytes) if bytes.len() <= MAX_OBSERVATION_BYTES => Observation::Value { value },
        Ok(bytes) => Observation::Omitted { bytes: bytes.len() },
        Err(_) => Observation::Error {
            message: "observation serialization failed".into(),
        },
    }
}

fn bounded_message(message: &str) -> String {
    message.chars().take(1024).collect()
}

#[derive(Debug, Serialize)]
pub struct CheckResult {
    pub command: String,
    pub pointer: String,
    pub passed: bool,
    pub observation: Observation,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Tool {
        turn: usize,
        command: String,
        input: Value,
        observation: Observation,
    },
    Finish {
        turn: usize,
        summary: String,
        accepted: bool,
        checks: Vec<CheckResult>,
    },
    Rejected {
        turn: usize,
        message: String,
    },
    Stopped {
        message: String,
    },
}

#[derive(Serialize)]
pub struct Context<'a> {
    pub task: &'a str,
    pub remaining_turns: usize,
    pub tools: Vec<&'a CommandInfo>,
    pub checks: &'a [crate::Check],
    pub history: &'a [Event],
    pub omitted_events: usize,
}

#[derive(Serialize)]
pub struct Report<'a> {
    pub status: Status,
    pub turns: usize,
    pub summary: Option<&'a str>,
    pub events: &'a [Event],
}

/// Replaceable model adapter. Implementations decide; the harness executes.
pub trait Model {
    fn decide(&mut self, context: &Context<'_>) -> Result<Decision>;
}

/// One bounded task session. No model adapter receives an Engine reference.
pub struct Session {
    config: Config,
    status: Status,
    turns: usize,
    summary: Option<String>,
    events: Vec<Event>,
}

impl Session {
    pub fn new(engine: &Engine, config: Config) -> Result<Self> {
        config.validate(engine)?;
        Ok(Self {
            config,
            status: Status::Running,
            turns: 0,
            summary: None,
            events: Vec::new(),
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn context<'a>(&'a self, engine: &'a Engine) -> Context<'a> {
        let start = self.events.len().saturating_sub(CONTEXT_EVENTS);
        Context {
            task: &self.config.task,
            remaining_turns: self.config.max_turns.saturating_sub(self.turns),
            tools: engine
                .inspect()
                .commands
                .into_iter()
                .filter(|command| self.config.permits(&command.name))
                .collect(),
            checks: &self.config.checks,
            history: &self.events[start..],
            omitted_events: start,
        }
    }

    pub fn report(&self) -> Report<'_> {
        Report {
            status: self.status,
            turns: self.turns,
            summary: self.summary.as_deref(),
            events: &self.events,
        }
    }

    fn begin_turn(&mut self) -> Result<()> {
        if self.status != Status::Running {
            return Err(Error("session is no longer running".into()));
        }
        self.turns += 1;
        Ok(())
    }

    fn enforce_budget(&mut self) {
        if self.status == Status::Running && self.turns >= self.config.max_turns {
            self.status = Status::BudgetExhausted;
        }
    }

    fn reject_current(&mut self, message: &str) {
        self.events.push(Event::Rejected {
            turn: self.turns,
            message: bounded_message(message),
        });
        self.enforce_budget();
    }

    /// Malformed externally supplied decisions consume a turn as well.
    pub fn reject(&mut self, message: &str) -> Result<()> {
        self.begin_turn()?;
        self.reject_current(message);
        Ok(())
    }

    /// The caller owns the engine and applies one decision at a safe boundary.
    pub fn apply(&mut self, engine: &mut Engine, decision: Decision) -> Result<()> {
        self.begin_turn()?;
        let size = serde_json::to_vec(&decision)
            .map_err(|error| Error(error.to_string()))?
            .len();
        if size > MAX_ACTION_BYTES {
            self.reject_current("decision exceeds byte limit");
            return Ok(());
        }
        match decision {
            Decision::Call { command, input } => {
                let observation = if !self.config.permits(&command) {
                    Observation::Denied
                } else {
                    match engine.invoke(&command, input.clone()) {
                        Ok(value) => bounded(value),
                        Err(error) => Observation::Error {
                            message: bounded_message(&error.to_string()),
                        },
                    }
                };
                self.events.push(Event::Tool {
                    turn: self.turns,
                    command,
                    input,
                    observation,
                });
            }
            Decision::Finish { summary } => {
                let checks: Vec<_> = self
                    .config
                    .checks
                    .iter()
                    .map(|check| {
                        let (passed, observation) =
                            match engine.invoke(&check.command, check.input.clone()) {
                                Ok(value) => {
                                    let passed =
                                        value.pointer(&check.pointer) == Some(&check.expected);
                                    (passed, bounded(value))
                                }
                                Err(error) => (
                                    false,
                                    Observation::Error {
                                        message: bounded_message(&error.to_string()),
                                    },
                                ),
                            };
                        CheckResult {
                            command: check.command.clone(),
                            pointer: check.pointer.clone(),
                            passed,
                            observation,
                        }
                    })
                    .collect();
                let accepted = checks.iter().all(|check| check.passed);
                if accepted {
                    self.status = if checks.is_empty() {
                        Status::CompletedUnverified
                    } else {
                        Status::Verified
                    };
                    self.summary = Some(summary.clone());
                }
                self.events.push(Event::Finish {
                    turn: self.turns,
                    summary,
                    accepted,
                    checks,
                });
            }
        }
        self.enforce_budget();
        Ok(())
    }

    pub fn abort(&mut self, message: &str) {
        if self.status == Status::Running {
            self.status = Status::Aborted;
            self.events.push(Event::Stopped {
                message: bounded_message(message),
            });
        }
    }

    /// Sequential headless orchestration. Never run this loop on a frame thread.
    pub fn run(&mut self, engine: &mut Engine, model: &mut dyn Model) -> Result<()> {
        while self.status == Status::Running {
            let decision = model.decide(&self.context(engine));
            match decision {
                Ok(decision) => self.apply(engine, decision)?,
                Err(error) => {
                    self.status = Status::ModelError;
                    self.events.push(Event::Stopped {
                        message: bounded_message(&error.to_string()),
                    });
                }
            }
        }
        Ok(())
    }
}
