//! Opt-in local control of the running editor for agents (`--control-stdio`).
//! The same JSONL protocol as `axiom serve`: inspect, describe, observe and
//! call. A worker thread owns blocking stdin/stdout; requests run on the
//! window thread between frames, one at a time, against the editor's engine
//! (project commands, WASM tools, `wasm.*`). stdout carries only replies;
//! diagnostics go to stderr. It is a trusted local channel, not a network
//! service.
use axiom_core::{Engine, Error, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

const MAX_LINE: u64 = 65536;
pub(crate) const FLAG: &str = "--control-stdio";

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Inspect {
        id: Value,
    },
    Describe {
        id: Value,
        command: String,
    },
    Observe {
        id: Value,
        command: String,
        input: Value,
    },
    Call {
        id: Value,
        command: String,
        input: Value,
    },
}

struct Envelope {
    request: Request,
    reply: SyncSender<Value>,
}

/// Window-thread side of the bridge.
pub(crate) struct Control {
    incoming: Receiver<Envelope>,
}

fn error(id: Value, message: impl ToString) -> Value {
    json!({"id": id, "error": {"message": message.to_string()}})
}

fn dispatch(engine: &mut Engine, request: Request) -> Value {
    let (id, result) = match request {
        Request::Inspect { id } => (
            id,
            serde_json::to_value(engine.inspect()).map_err(|e| Error(e.to_string())),
        ),
        Request::Describe { id, command } => (
            id,
            engine
                .describe(&command)
                .and_then(|info| serde_json::to_value(info).map_err(|e| Error(e.to_string()))),
        ),
        Request::Observe { id, command, input } => (id, engine.observe(&command, input)),
        Request::Call { id, command, input } => (id, engine.invoke(&command, input)),
    };
    match result {
        Ok(value) => json!({"id": id, "result": value}),
        Err(e) => error(id, e),
    }
}

fn parse(line: &[u8]) -> std::result::Result<Request, Value> {
    let value: Value = serde_json::from_slice(line).map_err(|e| error(Value::Null, e))?;
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|e| error(id, e))
}

/// Read bounded lines, forward each request and write one reply per line.
fn transport(
    mut input: impl BufRead,
    mut output: impl Write,
    mut call: impl FnMut(Request) -> Option<Value>,
) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() as u64 > MAX_LINE {
            writeln!(
                output,
                "{}",
                error(
                    Value::Null,
                    "request exceeds 65536 bytes; control input closed"
                )
            )?;
            output.flush()?;
            break;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = match parse(&line) {
            Ok(request) => match call(request) {
                Some(reply) => reply,
                None => break,
            },
            Err(response) => response,
        };
        writeln!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}

impl Control {
    /// Start the stdin/stdout worker. `wake` asks the window thread to call
    /// [`Control::service`].
    pub(crate) fn start(wake: impl Fn() -> bool + Send + 'static) -> Result<Self> {
        let (sender, incoming) = sync_channel::<Envelope>(1);
        std::thread::Builder::new()
            .name("axiom-control".into())
            .spawn(move || {
                let result = transport(io::stdin().lock(), io::stdout().lock(), |request| {
                    let (reply, receiver) = sync_channel(1);
                    sender.send(Envelope { request, reply }).ok()?;
                    if !wake() {
                        return None;
                    }
                    receiver.recv().ok()
                });
                if let Err(error) = result {
                    eprintln!("control transport: {error}");
                }
            })
            .map_err(|error| Error(error.to_string()))?;
        Ok(Self { incoming })
    }

    /// Answer pending requests; true if any ran (the UI should redraw).
    pub(crate) fn service(&self, engine: &mut Engine) -> bool {
        let mut ran = false;
        while let Ok(envelope) = self.incoming.try_recv() {
            let _ = envelope.reply.send(dispatch(engine, envelope.request));
            ran = true;
        }
        ran
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Echo;
    impl axiom_core::Plugin for Echo {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn build(&self, context: &mut axiom_core::PluginContext) -> Result<()> {
            context.command("say", "Echo.", json!({}), json!({}), |_, input| Ok(input))?;
            context.read_command("ping", "Ping.", json!({}), json!({}), |_, _| {
                Ok(json!("pong"))
            })
        }
    }

    #[test]
    fn transport_dispatches_and_recovers_from_bad_lines() {
        let mut engine = Engine::new();
        engine.add(Echo).unwrap();
        let input = concat!(
            "{\"id\":1,\"method\":\"call\",\"command\":\"echo.say\",\"input\":[1]}\n",
            "not json\n",
            "\n",
            "{\"id\":2,\"method\":\"observe\",\"command\":\"echo.say\",\"input\":{}}\n",
            "{\"id\":3,\"method\":\"observe\",\"command\":\"echo.ping\",\"input\":{}}\n",
            "{\"id\":4,\"method\":\"describe\",\"command\":\"echo.ping\"}\n",
        );
        let mut output = Vec::new();
        transport(Cursor::new(input), &mut output, |request| {
            Some(dispatch(&mut engine, request))
        })
        .unwrap();
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 5);
        assert_eq!(replies[0]["result"], json!([1]));
        assert!(replies[1]["error"].is_object());
        assert!(replies[2]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("write access"));
        assert_eq!(replies[3]["result"], "pong");
        assert_eq!(replies[4]["result"]["access"], "read");
    }

    #[test]
    fn oversized_lines_close_the_channel() {
        let mut line = vec![b' '; MAX_LINE as usize + 10];
        line.push(b'\n');
        let mut output = Vec::new();
        transport(Cursor::new(line), &mut output, |_| Some(Value::Null)).unwrap();
        assert!(String::from_utf8(output).unwrap().contains("exceeds"));
    }
}
