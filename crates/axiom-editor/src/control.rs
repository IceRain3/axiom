//! Opt-in local control of the running editor for agents (`--control-stdio`).
//! The same JSONL protocol as `axiom serve`: inspect, describe, observe and
//! call. A worker thread owns blocking stdin/stdout; requests run on the
//! window thread between frames, one at a time, against the editor's engine
//! (project commands, WASM tools, `wasm.*`). stdout carries only replies;
//! diagnostics go to stderr. It is a trusted local channel, not a network
//! service.
use crate::shell::{ProjectSession, WindowRequest};
use axiom_core::{Engine, Error, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};

const MAX_LINE: u64 = 65536;
pub(crate) const FLAG: &str = "--control-stdio";

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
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

/// Like [`dispatch`], with what the command asks of the editor's window: its
/// result then replaces the reply ([`reply_with`]).
pub(crate) fn dispatch_to_window(
    engine: &mut Engine,
    request: Request,
) -> (Value, Option<WindowRequest>) {
    if let Some(session) = engine.services_mut().get_mut::<ProjectSession>() {
        session.receive_window_request();
    }
    let reply = dispatch(engine, request);
    let asked = engine
        .services_mut()
        .get_mut::<ProjectSession>()
        .and_then(ProjectSession::take_window_request);
    (reply, asked)
}

/// The reply to the same request with another result.
pub(crate) fn reply_with(reply: &Value, result: Result<Value>) -> Value {
    let id = reply["id"].clone();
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

    /// Answer pending requests with `answer`; true if any ran (the UI
    /// should redraw).
    pub(crate) fn service(&self, mut answer: impl FnMut(Request) -> Value) -> bool {
        let mut ran = false;
        while let Ok(envelope) = self.incoming.try_recv() {
            let _ = envelope.reply.send(answer(envelope.request));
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
    fn only_the_control_channel_reaches_the_window() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/orb-run");
        let mut app =
            crate::shell::build_with_wasm_plugins(&root, Vec::new(), Vec::new(), None, None)
                .unwrap();
        let engine = app.engine_mut();
        let ask = |engine: &mut Engine, command: &str, input: Value| {
            let request = Request::Call {
                id: json!(7),
                command: format!("project_session.{command}"),
                input,
            };
            dispatch_to_window(engine, request)
        };
        let (reply, asked) = ask(engine, "play", json!({}));
        assert_eq!(asked, Some(WindowRequest::Play));
        let done = reply_with(&reply, Ok(json!({"playing": true})));
        assert_eq!(done, json!({"id": 7, "result": {"playing": true}}));
        let failed = reply_with(&reply, Err(Error("no camera".into())));
        assert_eq!(failed["error"]["message"], "no camera");
        assert_eq!(ask(engine, "stop", json!({})).1, Some(WindowRequest::Stop));
        // A build waits for the scene too.
        let (_, asked) = ask(engine, "build", json!({"run": true}));
        assert_eq!(asked, Some(WindowRequest::Build(true)));
        // An ordinary command asks for nothing.
        assert_eq!(ask(engine, "undo", json!({})).1, None);
        // Plugins and the built-in agent call commands without the window.
        let refused = engine.invoke("project_session.play", json!({}));
        assert!(refused.unwrap_err().0.contains("--control-stdio"));
        // A new project: an absolute path, and no unsaved changes lost.
        let (reply, asked) = ask(engine, "new_project", json!({"path": "Game"}));
        assert!(asked.is_none() && reply["error"].is_object());
        let folder = std::env::temp_dir().join("axiom-control-project");
        let input = json!({"path": folder});
        let wanted = Some(WindowRequest::NewProject(folder));
        assert_eq!(ask(engine, "new_project", input.clone()).1, wanted);
        // With nothing to lose a scene is opened at once.
        let scene = json!({"path": "Scenes/orb-run-scripted.ascene"});
        let (_, asked) = ask(engine, "request_open", scene);
        assert!(matches!(asked, Some(WindowRequest::Open(_))));
        engine
            .invoke("project_session.add_object", json!({"type": "empty"}))
            .unwrap();
        let (reply, asked) = ask(engine, "new_project", input.clone());
        assert!(asked.is_none() && reply["error"].is_object());
        let mut input = input;
        input["discard_changes"] = json!(true);
        assert_eq!(ask(engine, "new_project", input).1, wanted);
        // A scene: never "open" while the window still asks about changes.
        let input = json!({"path": "Scenes/orb-run-scripted.ascene"});
        let (reply, asked) = ask(engine, "request_open", input.clone());
        assert_eq!(asked, None);
        assert_eq!(reply["result"]["opened"], false);
        let why = reply["result"]["waiting"].as_str().unwrap();
        assert!(why.contains("discard_changes"));
        let mut discard = input.clone();
        discard["discard_changes"] = json!(true);
        let refused = engine.invoke("project_session.request_open", discard.clone());
        assert!(refused.unwrap_err().0.contains("--control-stdio"));
        let (_, asked) = ask(engine, "request_open", discard);
        assert!(
            matches!(asked, Some(WindowRequest::Open(path)) if path.ends_with("orb-run-scripted.ascene"))
        );
        // Nothing is left for the window to ask about.
        let session = engine.services_mut().get_mut::<ProjectSession>().unwrap();
        assert_eq!(session.take_open_request(), None);
        // A plugin asks as before, and hears that the scene is not open yet.
        let reply = engine.invoke("project_session.request_open", input);
        assert_eq!(reply.unwrap()["opened"], false);
        let wrong = json!({"path": "Scenes/none.ascene"});
        assert!(ask(engine, "request_open", wrong).0["error"].is_object());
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
