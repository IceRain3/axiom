use axiom::prelude::*;
use serde_json::{json, Value};
use std::process::ExitCode;

fn run(args: &[String]) -> std::result::Result<Value, Box<dyn std::error::Error>> {
    let mut engine = Engine::new();
    engine.add(CorePlugin)?;
    match args {
        [command] if command == "inspect" => Ok(serde_json::to_value(engine.inspect())?),
        [command, name, input] if command == "call" => {
            Ok(engine.invoke(name, serde_json::from_str(input)?)?)
        }
        _ => Err("usage: axiom inspect | axiom call <command> <json>".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(value) => {
            println!("{value:#}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", json!({"error": error.to_string()}));
            ExitCode::FAILURE
        }
    }
}
