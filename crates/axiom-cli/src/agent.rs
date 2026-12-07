use crate::CliResult;
use axiom::Engine;
use axiom_harness::{Config, Decision, Session, Status};
use serde_json::json;
use std::io::{self, BufRead, Write};

fn load_config(path: &str) -> CliResult<Config> {
    let bytes = std::fs::read(path)?;
    if bytes.len() > 262_144 {
        return Err("agent config exceeds byte limit".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Pull-based adapter protocol: emit context, receive one decision, repeat.
fn serve(
    engine: &mut Engine,
    session: &mut Session,
    input: impl BufRead,
    mut output: impl Write,
) -> CliResult<()> {
    let mut lines = input.lines();
    while session.status() == Status::Running {
        writeln!(
            output,
            "{}",
            json!({"type": "context", "context": session.context(engine)})
        )?;
        output.flush()?;
        let Some(line) = lines.next() else {
            session.abort("decision stream closed");
            break;
        };
        let line = line?;
        if line.len() > 16_384 {
            session.reject("decision exceeds byte limit")?;
            continue;
        }
        match serde_json::from_str::<Decision>(&line) {
            Ok(decision) => session.apply(engine, decision)?,
            Err(error) => session.reject(&error.to_string())?,
        }
    }
    writeln!(
        output,
        "{}",
        json!({"type": "report", "report": session.report()})
    )?;
    output.flush()?;
    Ok(())
}

#[cfg(feature = "http")]
fn run_http(engine: &mut Engine, session: &mut Session) -> CliResult<()> {
    use axiom_harness::http::ChatCompletions;

    let endpoint = std::env::var("AXIOM_MODEL_ENDPOINT")?;
    let model = std::env::var("AXIOM_MODEL")?;
    let key = std::env::var("AXIOM_API_KEY").ok();
    let mut model = ChatCompletions::new(&endpoint, model, key)?;
    session.run(engine, &mut model)?;
    println!("{}", serde_json::to_string_pretty(&session.report())?);
    Ok(())
}

pub(crate) fn run(engine: &mut Engine, args: &[String]) -> CliResult<()> {
    let [mode, path] = args else {
        return Err(
            "usage: axiom agent serve <config.json> | axiom agent run <config.json>".into(),
        );
    };
    let mut session = Session::new(engine, load_config(path)?)?;
    match mode.as_str() {
        "serve" => serve(
            engine,
            &mut session,
            io::stdin().lock(),
            io::stdout().lock(),
        )?,
        "run" => {
            #[cfg(feature = "http")]
            run_http(engine, &mut session)?;
            #[cfg(not(feature = "http"))]
            return Err("HTTP adapter disabled; rebuild axiom-cli with --features http".into());
        }
        _ => return Err("unknown agent mode; use serve or run".into()),
    }
    match session.status() {
        Status::Verified | Status::CompletedUnverified => Ok(()),
        _ => Err("agent did not complete successfully; see report".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn external_agent_stream_runs_to_verified_report() {
        let mut engine = crate::engine().unwrap();
        let config: Config = serde_json::from_value(json!({
            "task": "Move a ship",
            "allow": ["world.spawn", "world.step", "world.get"],
            "checks": [{
                "command": "world.get",
                "input": {"id": 1},
                "pointer": "/position/0",
                "expected": 1.0
            }]
        }))
        .unwrap();
        let mut session = Session::new(&engine, config).unwrap();
        let decisions = concat!(
            "{\"action\":\"call\",\"command\":\"world.spawn\",\"input\":{\"name\":\"ship\",\"velocity\":[60,0]}}\n",
            "{\"action\":\"call\",\"command\":\"world.step\",\"input\":{\"steps\":1}}\n",
            "{\"action\":\"finish\",\"summary\":\"Moved\"}\n"
        );
        let mut output = Vec::new();
        serve(
            &mut engine,
            &mut session,
            Cursor::new(decisions),
            &mut output,
        )
        .unwrap();
        assert_eq!(session.status(), Status::Verified);
        let text = String::from_utf8(output).unwrap();
        let last: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last["report"]["status"], "verified");
    }
}
