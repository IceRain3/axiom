use axiom::prelude::*;
use axiom_harness::{Check, Config, Context, Decision, Event, Model, Observation, Session, Status};
use serde_json::json;
use std::collections::VecDeque;

struct Script(VecDeque<Decision>);

impl Model for Script {
    fn decide(&mut self, _: &Context<'_>) -> Result<Decision> {
        self.0
            .pop_front()
            .ok_or_else(|| Error("script exhausted".into()))
    }
}

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.add(CorePlugin).unwrap().add(RuntimePlugin).unwrap();
    engine
}

fn config() -> Config {
    Config {
        task: "Spawn a ship and move it one unit".into(),
        allow: ["world.spawn", "world.step", "world.get"]
            .map(str::to_owned)
            .to_vec(),
        max_turns: 8,
        checks: vec![Check {
            command: "world.get".into(),
            input: json!({"id": 1}),
            pointer: "/position/0".into(),
            expected: json!(1.0),
        }],
    }
}

fn call(command: &str, input: serde_json::Value) -> Decision {
    Decision::Call {
        command: command.into(),
        input,
    }
}

fn finish() -> Decision {
    Decision::Finish {
        summary: "Done".into(),
    }
}

#[test]
fn retries_failed_verification_and_completes() {
    let mut engine = engine();
    let mut session = Session::new(&engine, config()).unwrap();
    let mut model = Script(VecDeque::from([
        call("world.spawn", json!({"name": "ship", "velocity": [60, 0]})),
        finish(),
        call("world.step", json!({"steps": 1})),
        finish(),
    ]));
    session.run(&mut engine, &mut model).unwrap();
    assert_eq!(session.status(), Status::Verified);
    assert_eq!(session.report().turns, 4);
    assert!(matches!(
        session.report().events[1],
        Event::Finish {
            accepted: false,
            ..
        }
    ));
}

#[test]
fn denied_command_cannot_mutate_world() {
    let mut engine = engine();
    let mut session = Session::new(&engine, config()).unwrap();
    assert!(!session
        .context(&engine)
        .tools
        .iter()
        .any(|tool| tool.name == "world.despawn"));
    session
        .apply(&mut engine, call("world.spawn", json!({"name": "ship"})))
        .unwrap();
    session
        .apply(&mut engine, call("world.despawn", json!({"id": 1})))
        .unwrap();
    assert!(matches!(
        session.report().events[1],
        Event::Tool {
            observation: Observation::Denied,
            ..
        }
    ));
    assert!(engine.services().get::<World>().unwrap().get(1).is_ok());
}

#[test]
fn budget_includes_invalid_and_denied_actions() {
    let mut engine = engine();
    let mut config = config();
    config.max_turns = 2;
    let mut session = Session::new(&engine, config).unwrap();
    session.reject("invalid JSON").unwrap();
    session
        .apply(&mut engine, call("world.despawn", json!({"id": 1})))
        .unwrap();
    assert_eq!(session.status(), Status::BudgetExhausted);
    assert!(session.apply(&mut engine, finish()).is_err());
}

#[test]
fn model_summary_alone_is_not_verification() {
    let mut engine = engine();
    let mut config = config();
    config.checks.clear();
    config.allow.clear();
    let mut session = Session::new(&engine, config).unwrap();
    session.apply(&mut engine, finish()).unwrap();
    assert_eq!(session.status(), Status::CompletedUnverified);
}

#[test]
fn verifier_must_use_an_allowed_command() {
    let engine = engine();
    let mut config = config();
    config.allow.retain(|name| name != "world.get");
    assert!(Session::new(&engine, config).is_err());
}

#[test]
fn verifier_cannot_use_write_command_even_when_allowed() {
    let engine = engine();
    let mut config = config();
    config.checks[0].command = "world.spawn".into();
    config.checks[0].input = json!({"name":"must not spawn"});
    assert!(Session::new(&engine, config).is_err());
    assert!(engine
        .services()
        .get::<World>()
        .unwrap()
        .entities()
        .is_empty());
}

#[test]
fn model_failure_is_reported() {
    let mut engine = engine();
    let mut session = Session::new(&engine, config()).unwrap();
    let mut model = Script(VecDeque::new());
    session.run(&mut engine, &mut model).unwrap();
    assert_eq!(session.status(), Status::ModelError);
}

#[test]
fn oversized_actions_do_not_execute() {
    let mut engine = engine();
    let mut session = Session::new(&engine, config()).unwrap();
    session
        .apply(
            &mut engine,
            call("world.spawn", json!({"name": "x".repeat(20_000)})),
        )
        .unwrap();
    assert!(matches!(session.report().events[0], Event::Rejected { .. }));
    assert!(engine
        .services()
        .get::<World>()
        .unwrap()
        .entities()
        .is_empty());
}
