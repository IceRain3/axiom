//! Opt-in trusted local JSONL transport. The worker owns blocking I/O.
//! The window thread processes at most one outstanding request per wake.
use super::Desktop;
use axiom_core::{Engine, Error, Result};
use axiom_editor::{
    live::{self, LiveState, Visual},
    live_scene::SceneState,
    Editor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use winit::event_loop::EventLoopProxy;

const MAX_LINE: u64 = 65536;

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

pub(super) struct Control {
    engine: Engine,
    incoming: Receiver<Envelope>,
}

fn error(id: Value, message: impl ToString) -> Value {
    json!({"id":id,"error":{"message":message.to_string()}})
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
        Ok(value) => json!({"id":id,"result":value}),
        Err(e) => error(id, e),
    }
}

fn parse(line: &[u8]) -> std::result::Result<Request, Value> {
    let value: Value = serde_json::from_slice(line).map_err(|e| error(Value::Null, e))?;
    let id = value.get("id").cloned().unwrap_or(Value::Null);
    serde_json::from_value(value).map_err(|e| error(id, e))
}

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
    pub(super) fn start(proxy: EventLoopProxy<()>) -> Result<Self> {
        let engine = live::engine()?;
        let (sender, incoming) = sync_channel::<Envelope>(1);
        std::thread::Builder::new()
            .name("axiom-control".into())
            .spawn(move || {
                let result = transport(io::stdin().lock(), io::stdout().lock(), |request| {
                    let (reply, receiver) = sync_channel(1);
                    sender.send(Envelope { request, reply }).ok()?;
                    proxy.send_event(()).ok()?;
                    receiver.recv().ok()
                });
                if let Err(error) = result {
                    eprintln!("Control transport: {error}");
                }
            })
            .map_err(|error| Error(error.to_string()))?;
        Ok(Self { engine, incoming })
    }
}

impl Desktop {
    pub(super) fn service_control(&mut self) {
        if self.renderer.is_none() {
            return;
        }
        let Some(mut control) = self.control.take() else {
            return;
        };
        if let Ok(envelope) = control.incoming.try_recv() {
            let visual = Visual {
                materials: self
                    .assets
                    .iter()
                    .map(|(path, batch)| (path.clone(), batch.settings))
                    .collect(),
                lighting: self.light_rig.clone(),
                post: self.post,
                environment: self.environment,
                shadows: self.shadows,
                local_enabled: self.local_enabled,
                normal_mapping: self.normal_mapping,
            };
            let editable =
                self.play.is_none() && self.animation_pose.is_none() && self.drag.is_none();
            control
                .engine
                .services_mut()
                .get_mut::<LiveState>()
                .expect("live state")
                .sync(visual.clone(), self.appearance_assets(), editable);
            let revision = self.editor.revision();
            let state = control
                .engine
                .services_mut()
                .get_mut::<SceneState>()
                .expect("scene state");
            state.editor = Some(std::mem::replace(
                &mut self.editor,
                Editor::new(axiom_scene::Scene::default()),
            ));
            state.assets = self.assets.keys().cloned().collect();
            state.editable = editable;
            let reply = dispatch(&mut control.engine, envelope.request);
            self.editor = control
                .engine
                .services_mut()
                .get_mut::<SceneState>()
                .expect("scene state")
                .editor
                .take()
                .expect("attached editor");
            if self.editor.revision() != revision {
                self.select(self.selected);
                self.status = "External scene transaction applied".into();
            }
            let next = control
                .engine
                .services()
                .get::<LiveState>()
                .expect("live state")
                .visual();
            if next != &visual {
                for (path, settings) in &next.materials {
                    if let Some(batch) = self.assets.get_mut(path) {
                        batch.settings = *settings;
                    }
                }
                self.light_rig = next.lighting.clone();
                self.post = next.post;
                self.environment = next.environment;
                self.shadows = next.shadows;
                self.local_enabled = next.local_enabled;
                self.normal_mapping = next.normal_mapping;
                self.status = "External visual transaction applied".into();
            }
            // Capacity one and one reply per request: never wait for the worker.
            let _ = envelope.reply.try_send(reply);
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        self.control = Some(control);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn transport_recovers_and_bounds_input() {
        let mut input = b"not json\n{\"id\":1,\"method\":\"inspect\"}\n".to_vec();
        input.extend(vec![b'x'; MAX_LINE as usize + 1]);
        let mut output = Vec::new();
        let mut engine = live::engine().unwrap();
        transport(Cursor::new(input), &mut output, |request| {
            Some(dispatch(&mut engine, request))
        })
        .unwrap();
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 3);
        assert!(replies[0]["error"].is_object());
        assert_eq!(replies[1]["result"]["plugins"], json!(["live"]));
        assert!(replies[2]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exceeds"));
    }
}
