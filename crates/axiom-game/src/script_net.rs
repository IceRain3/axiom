//! `ctx.net_…`: messages of bytes to other computers. The project has to
//! allow it; what comes in is a list of bytes, which scripts read with care.
use crate::behaviors::{Message, MAX_MESSAGES};
use crate::buffers::{Buffer, Kind, Values};
use crate::script_api::Ctx;
use crate::script_host::{lock, Cell, Host};
use crate::script_math::{fail, Outcome};
use axiom_net::{Endpoint, Event, Options, SERVER};
use rhai::{Array, Dynamic, Engine, ImmutableString, Map, INT};
use std::sync::Arc;

/// What the project lets its scripts do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Forbidden,
    /// Calls succeed and nobody is ever there: checks of a project, which
    /// must not depend on others.
    Alone,
    Open,
}

/// The network of one game.
#[derive(Clone, Default)]
pub(crate) struct Net {
    pub access: Access,
    /// Only the same game is talked to.
    pub game: Arc<str>,
    endpoint: Option<Arc<Endpoint>>,
    /// Playing alone: whether as a server.
    alone: Option<bool>,
}

fn told<T>(result: axiom_core::Result<T>) -> Outcome<T> {
    result.or_else(|error| fail(error.0))
}

impl Net {
    /// Off the network, as allowed as before.
    pub fn fresh(old: &Self) -> Self {
        Self {
            access: old.access,
            game: old.game.clone(),
            ..Self::default()
        }
    }

    /// Take the connections of the scene before this one.
    pub fn go_on(&mut self, before: Self) {
        if self.access != Access::Forbidden {
            (self.endpoint, self.alone) = (before.endpoint, before.alone);
        }
    }

    fn is_on(&self) -> bool {
        self.endpoint.is_some() || self.alone.is_some()
    }

    fn may_start(&self) -> Outcome<()> {
        if self.access == Access::Forbidden {
            return fail("the network is off: allow it in File › Build settings");
        }
        if self.is_on() {
            return fail("the game is on the network already: ctx.net_disconnect() first");
        }
        Ok(())
    }

    fn state(&self) -> Dynamic {
        let endpoint = self.endpoint.as_ref();
        let server = endpoint.map(|end| end.is_server()).or(self.alone);
        let peers = endpoint.map(|end| end.peers()).unwrap_or_default();
        let mut map = Map::new();
        let role = match server {
            None => "",
            Some(true) => "server",
            Some(false) => "client",
        };
        map.insert("role".into(), Dynamic::from(ImmutableString::from(role)));
        let connected = server == Some(true) || !peers.is_empty();
        map.insert("connected".into(), Dynamic::from(connected));
        let peers = peers.into_iter().map(|peer| Dynamic::from(INT::from(peer)));
        map.insert("peers".into(), Dynamic::from(peers.collect::<Array>()));
        let port = endpoint.and_then(|end| end.port()).unwrap_or(0);
        map.insert("port".into(), Dynamic::from(INT::from(port)));
        Dynamic::from(map)
    }
}

impl Host {
    pub(crate) fn net_state(&self) -> Dynamic {
        self.net.state()
    }

    /// Hand what came in to the scripts, as calls of this tick.
    pub(crate) fn net_receive(&mut self) {
        let Some(endpoint) = self.net.endpoint.clone() else {
            return;
        };
        // The rest waits; when too much does, the endpoint takes no more.
        let room = (MAX_MESSAGES / 2).saturating_sub(self.messages.len());
        for event in endpoint.take_events(room) {
            let (function, value) = match event {
                Event::Connected(peer) => ("on_net_connect", Dynamic::from(INT::from(peer))),
                Event::Disconnected { peer, reason } => {
                    if peer == SERVER {
                        self.net.endpoint = None;
                    }
                    let mut map = Map::new();
                    map.insert("peer".into(), Dynamic::from(INT::from(peer)));
                    let reason = ImmutableString::from(reason.name());
                    map.insert("reason".into(), Dynamic::from(reason));
                    ("on_net_disconnect", Dynamic::from(map))
                }
                Event::Message { peer, data, fast } => {
                    // No room for its lists: the message is lost, not the game.
                    let Ok(data) = Buffer::new(&self.memory, Values::Bytes(data)) else {
                        continue;
                    };
                    let mut map = Map::new();
                    map.insert("peer".into(), Dynamic::from(INT::from(peer)));
                    map.insert("data".into(), Dynamic::from(data));
                    map.insert("fast".into(), Dynamic::from(fast));
                    ("on_net_message", Dynamic::from(map))
                }
            };
            self.messages.push(Message {
                to: None,
                function: function.into(),
                value,
            });
        }
    }

    /// Send what the scripts gave in this tick.
    pub(crate) fn net_flush(&self) {
        if let Some(endpoint) = &self.net.endpoint {
            endpoint.flush();
        }
    }
}

fn options(map: Map) -> Outcome<Options> {
    let mut options = Options::default();
    for (key, value) in map {
        let whole = value
            .as_int()
            .ok()
            .and_then(|value| u32::try_from(value).ok());
        let Some(whole) = whole else {
            return fail(format!("{key} must be a whole number"));
        };
        match key.as_str() {
            "max_clients" => options.max_clients = whole as usize,
            "max_message" => options.max_message = whole as usize,
            "max_rate" => options.max_rate = whole,
            "max_messages" => options.max_messages = whole,
            _ => {
                return fail(format!(
                    "there is no option {key}: max_clients, max_message, max_rate, max_messages"
                ))
            }
        }
    }
    told(options.validate())?;
    Ok(options)
}

fn host(cell: &Cell, port: INT, all: Map) -> Outcome<()> {
    let options = options(all)?;
    let Ok(port) = u16::try_from(port) else {
        return fail("a port is 0…65535");
    };
    let mut host = lock(cell);
    host.net.may_start()?;
    if host.net.access == Access::Alone {
        host.net.alone = Some(true);
    } else {
        let endpoint = told(Endpoint::host(port, &host.net.game, options))?;
        host.net.endpoint = Some(Arc::new(endpoint));
    }
    Ok(())
}

fn connect(cell: &Cell, address: &str, all: Map) -> Outcome<()> {
    let options = options(all)?;
    let mut host = lock(cell);
    host.net.may_start()?;
    if host.net.access == Access::Alone {
        host.net.alone = Some(false);
    } else {
        let endpoint = told(Endpoint::connect(address.trim(), &host.net.game, options))?;
        host.net.endpoint = Some(Arc::new(endpoint));
    }
    Ok(())
}

/// Send to one peer or to all. True when everybody meant gets it queued.
fn send(cell: &Cell, to: Option<INT>, data: &Dynamic, fast: bool) -> Outcome<bool> {
    let endpoint = lock(cell).net.endpoint.clone();
    let text;
    let list;
    let bytes: &[u8] = if let Some(buffer) = data.read_lock::<Buffer>() {
        list = buffer.clone();
        let values = list.read();
        let Values::Bytes(bytes) = &*values else {
            return fail(format!(
                "a message is bytes, not {}: list.to_bytes()",
                values.kind().name()
            ));
        };
        return post(endpoint, to, bytes, fast);
    } else if let Some(string) = data.read_lock::<ImmutableString>() {
        text = string.clone();
        text.as_bytes()
    } else {
        return fail(format!(
            "a message is bytes or a text, not {}",
            data.type_name()
        ));
    };
    post(endpoint, to, bytes, fast)
}

fn post(
    endpoint: Option<Arc<Endpoint>>,
    to: Option<INT>,
    bytes: &[u8],
    fast: bool,
) -> Outcome<bool> {
    let Some(endpoint) = endpoint else {
        return Ok(false);
    };
    let peers = match to {
        Some(peer) => u32::try_from(peer).into_iter().collect(),
        None => endpoint.peers(),
    };
    let mut all = !peers.is_empty();
    for peer in peers {
        all &= told(endpoint.send(peer, bytes, fast))?;
    }
    Ok(all)
}

pub(crate) fn register(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn("net_host", move |_: &mut Ctx, port: INT| {
        host(&shared, port, Map::new())
    });
    let shared = cell.clone();
    engine.register_fn("net_host", move |_: &mut Ctx, port: INT, all: Map| {
        host(&shared, port, all)
    });
    let shared = cell.clone();
    engine.register_fn(
        "net_connect",
        move |_: &mut Ctx, address: ImmutableString| connect(&shared, &address, Map::new()),
    );
    let shared = cell.clone();
    engine.register_fn(
        "net_connect",
        move |_: &mut Ctx, address: ImmutableString, all: Map| connect(&shared, &address, all),
    );
    let shared = cell.clone();
    engine.register_fn("net_disconnect", move |_: &mut Ctx| {
        let mut host = lock(&shared);
        host.net.alone = None;
        host.net.endpoint = None;
    });
    let shared = cell.clone();
    engine.register_fn("net_disconnect", move |_: &mut Ctx, peer: INT| {
        let endpoint = lock(&shared).net.endpoint.clone();
        if let (Some(endpoint), Ok(peer)) = (endpoint, u32::try_from(peer)) {
            endpoint.disconnect(peer);
        }
    });
    let shared = cell.clone();
    engine.register_fn("net_send", move |_: &mut Ctx, peer: INT, data: Dynamic| {
        send(&shared, Some(peer), &data, false)
    });
    let shared = cell.clone();
    engine.register_fn(
        "net_send_fast",
        move |_: &mut Ctx, peer: INT, data: Dynamic| send(&shared, Some(peer), &data, true),
    );
    let shared = cell.clone();
    engine.register_fn("net_send_all", move |_: &mut Ctx, data: Dynamic| {
        send(&shared, None, &data, false)
    });
    let shared = cell.clone();
    engine.register_fn("net_send_all_fast", move |_: &mut Ctx, data: Dynamic| {
        send(&shared, None, &data, true)
    });
    let shared = cell.clone();
    engine.register_fn("net_ping", move |_: &mut Ctx, peer: INT| -> Dynamic {
        let endpoint = lock(&shared).net.endpoint.clone();
        endpoint
            .zip(u32::try_from(peer).ok())
            .and_then(|(endpoint, peer)| endpoint.ping(peer))
            .map_or(Dynamic::UNIT, Dynamic::from)
    });
    conversions(engine, cell);
}

/// Numbers and texts as bytes and back, the same on every computer.
fn conversions(engine: &mut Engine, cell: &Cell) {
    let shared = cell.clone();
    engine.register_fn("bytes", move |text: ImmutableString| -> Outcome<Buffer> {
        let memory = lock(&shared).memory.clone();
        told(Buffer::new(
            &memory,
            Values::Bytes(text.as_bytes().to_vec()),
        ))
    });
    for (name, kind) in [
        ("to_bytes", Kind::Bytes),
        ("to_ints", Kind::Ints),
        ("to_floats", Kind::Floats),
    ] {
        let shared = cell.clone();
        engine.register_fn(name, move |list: &mut Buffer| -> Outcome<Buffer> {
            let bytes = match &*list.read() {
                Values::Bytes(list) => list.clone(),
                Values::Ints(list) => list.iter().flat_map(|v| v.to_le_bytes()).collect(),
                Values::Floats(list) => list.iter().flat_map(|v| v.to_le_bytes()).collect(),
            };
            let whole = || bytes.as_chunks::<4>().0.iter().copied();
            if kind != Kind::Bytes && bytes.len() % 4 != 0 {
                return fail(format!(
                    "{name}: {} bytes are not whole numbers of 4 bytes",
                    bytes.len()
                ));
            }
            let values = match kind {
                Kind::Ints => Values::Ints(whole().map(i32::from_le_bytes).collect()),
                // A peer may send what is no number.
                Kind::Floats => Values::Floats(
                    whole()
                        .map(f32::from_le_bytes)
                        .map(|v| if v.is_finite() { v } else { 0.0 })
                        .collect(),
                ),
                Kind::Bytes => Values::Bytes(bytes),
            };
            let memory = lock(&shared).memory.clone();
            told(Buffer::new(&memory, values))
        });
    }
    engine.register_fn("to_text", |list: &mut Buffer| -> Dynamic {
        let values = list.read();
        let Values::Bytes(bytes) = &*values else {
            return Dynamic::UNIT;
        };
        std::str::from_utf8(bytes).map_or(Dynamic::UNIT, |text| {
            Dynamic::from(ImmutableString::from(text))
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_tests::{game_with, scene, script, steps, text};
    use crate::Game;

    fn play(source: &str, access: Access) -> Game {
        let places = [(1, "Main", None, [0.0; 3])];
        let mut game = game_with(
            &scene(&places),
            vec![],
            &[script(1, "Main", source)],
            |_| Ok(()),
        );
        game.allow_network(access, "Test");
        game
    }

    fn until(games: &mut [&mut Game], done: impl Fn(&[&mut Game]) -> bool) {
        for _ in 0..1000 {
            for game in games.iter_mut() {
                steps(game, 1);
            }
            if done(games) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let texts: Vec<String> = games.iter().map(|game| text(game, 1, "log")).collect();
        panic!("never: {texts:?}");
    }

    const LOG: &str = r#"
        fn on_net_connect(ctx, peer) { ctx.state.log += `+${peer} `; if ctx.net.role == "client" { hello(ctx); } }
        fn on_net_disconnect(ctx, event) { ctx.state.log += `-${event.peer} ${event.reason} `; }
    "#;

    #[test]
    fn scripts_of_two_games_talk_over_real_sockets() {
        let server = LOG.to_owned()
            + r#"
            fn start(ctx) { ctx.state.log = ""; ctx.net_host(0); ctx.state.port = ctx.net.port; }
            fn hello(ctx) {}
            fn on_net_message(ctx, event) {
                if event.data.len == 12 {
                    let at = event.data.to_floats();
                    ctx.state.log += `${at[0]} ${at[2]} `;
                    ctx.net_send(event.peer, "hello, мир");
                    return;
                }
                ctx.state.log += `${event.data.to_text()} ${event.fast} `;
                ctx.net_disconnect(event.peer);
            }"#;
        let mut server = play(&server, Access::Open);
        steps(&mut server, 1);
        let port = text(&server, 1, "port");
        let client = LOG.to_owned()
            + r#"
            fn start(ctx) { ctx.state.log = ""; ctx.net_connect("127.0.0.1:PORT"); }
            fn hello(ctx) { ctx.net_send(0, floats([1.5, 2, -3]).to_bytes()); }
            fn on_net_message(ctx, event) {
                ctx.state.log += event.data.to_text() + " ";
                ctx.state.sent = ctx.net_send_all_fast(bytes("quick"));
                ctx.state.peers = ctx.net.peers;
            }"#;
        let mut client = play(&client.replace("PORT", &port), Access::Open);
        until(&mut [&mut server, &mut client], |games| {
            games
                .iter()
                .all(|game| text(game, 1, "log").contains("kicked"))
        });
        assert_eq!(text(&server, 1, "log"), "+1 1.5 -3.0 quick true -1 kicked ");
        assert_eq!(text(&client, 1, "log"), "+0 hello, мир -0 kicked ");
        assert_eq!(text(&client, 1, "peers"), "[0]");
        // A restart leaves the network, and may come back to it.
        client.reset().unwrap();
        until(&mut [&mut server, &mut client], |games| {
            games
                .iter()
                .all(|game| text(game, 1, "log").contains("kicked"))
        });
    }

    const TRY: &str = r#"fn start(ctx) {
        ctx.state.log = "";
        for act in [|c| c.net_host(0), |c| c.net_host(0), |c| c.net_connect("a:1"),
            |c| c.net_host(99999), |c| c.net_host(0, #{ max_clients: 0 }), |c| c.net_host(0, #{ size: 1 }),
            |c| c.net_send(1, 5), |c| c.net_send(1, ints(3)), |c| c.net_send(1, "x"),
            |c| bytes(3).to_ints()] {
            try { act.call(ctx); ctx.state.log += "ok; "; } catch (error) { ctx.state.log += error + "; "; }
        }
        ctx.state.net = [ctx.net.role, ctx.net.connected, ctx.net.peers, ctx.net_send(1, "x"), ctx.net_ping(1)];
    }"#;

    #[test]
    fn the_network_is_off_until_allowed_and_mistakes_are_told() {
        let mut game = play(TRY, Access::Forbidden);
        steps(&mut game, 1);
        let log = text(&game, 1, "log");
        assert!(
            !log.starts_with("ok") && log.contains("the network is off"),
            "{log}"
        );
        assert_eq!(text(&game, 1, "net"), "[\"\", false, [], false, ()]");
        // A check has nobody to talk to, and says nothing of it.
        for access in [Access::Alone, Access::Open] {
            let mut game = play(TRY, access);
            steps(&mut game, 1);
            let log = text(&game, 1, "log");
            for part in [
                "ok; the game is on the network already",
                "a port is 0…65535",
                "max_clients is 1…256",
                "there is no option size",
                "a message is bytes or a text, not i64",
                "a message is bytes, not ints",
                "3 bytes are not whole numbers",
            ] {
                assert!(log.contains(part), "{access:?} {part}: {log}");
            }
            assert_eq!(text(&game, 1, "net"), "[\"server\", true, [], false, ()]");
        }
    }
}
