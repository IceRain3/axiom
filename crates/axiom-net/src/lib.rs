//! Messages of bytes between a server and its clients over UDP: reliable
//! ones, which all come, whole and in order, and fast ones, which may get
//! lost. Only the transport: what the bytes mean is the game's business.
//!
//! Everything that arrives is untrusted. A client proves that its address
//! is its own before the server remembers anything of it, a datagram counts
//! only from that address and with the number of the connection, and sizes,
//! rates and queues have limits. Nothing is encrypted.
#![forbid(unsafe_code)]

mod connection;
mod endpoint;

use axiom_core::{Error, Result};
use std::io::ErrorKind;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use endpoint::Core;

/// The server, as its clients know it. A server's clients are 1, 2, 3…
pub const SERVER: u32 = 0;
/// Longest fast message: it goes in one datagram.
pub const MAX_FAST: usize = 1100;
/// Limits of [`Options`].
pub const MAX_CLIENTS: usize = 256;
pub const MAX_MESSAGE: usize = 4 * 1024 * 1024;

/// What an endpoint takes from the others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Clients of a server at once.
    pub max_clients: usize,
    /// Bytes of a reliable message, in and out.
    pub max_message: usize,
    /// Bytes a second from one peer. What is over is not taken: fast
    /// messages are lost, reliable ones come later.
    pub max_rate: u32,
    /// Messages (and parts of long ones) a second from one peer.
    pub max_messages: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_clients: 16,
            max_message: 64 * 1024,
            max_rate: 1024 * 1024,
            max_messages: 2000,
        }
    }
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        let told = |what: &str| Err(Error(what.into()));
        if !(1..=MAX_CLIENTS).contains(&self.max_clients) {
            return told("max_clients is 1…256");
        }
        if !(1..=MAX_MESSAGE).contains(&self.max_message) {
            return told("max_message is 1…4194304 bytes");
        }
        if !(4096..=100 * 1024 * 1024).contains(&self.max_rate) {
            return told("max_rate is 4096…104857600 bytes a second");
        }
        if !(10..=100_000).contains(&self.max_messages) {
            return told("max_messages is 10…100000 a second");
        }
        Ok(())
    }
}

/// Why a connection ended or never began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The other side said goodbye, or this one did.
    Left,
    /// The server sent the client away.
    Kicked,
    /// Nothing was heard for ten seconds.
    Silence,
    /// Nobody answered at the address, or there is no such address.
    NoAnswer,
    Full,
    /// Another game, or another version of the engine's protocol.
    OtherGame,
    /// The peer sent a message over the limit, or nonsense.
    BadMessage,
}

impl Reason {
    /// The name scripts see.
    pub fn name(self) -> &'static str {
        match self {
            Reason::Left => "left",
            Reason::Kicked => "kicked",
            Reason::Silence => "silence",
            Reason::NoAnswer => "no_answer",
            Reason::Full => "full",
            Reason::OtherGame => "other_game",
            Reason::BadMessage => "bad_message",
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn of(code: u8) -> Self {
        [
            Reason::Left,
            Reason::Kicked,
            Reason::Silence,
            Reason::NoAnswer,
            Reason::Full,
            Reason::OtherGame,
            Reason::BadMessage,
        ]
        .get(usize::from(code))
        .copied()
        .unwrap_or(Reason::Left)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Connected(u32),
    Disconnected {
        peer: u32,
        reason: Reason,
    },
    Message {
        peer: u32,
        data: Vec<u8>,
        fast: bool,
    },
}

struct Shared {
    core: Mutex<Core>,
    /// Open once the address is known.
    socket: OnceLock<UdpSocket>,
    start: Instant,
}

impl Shared {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Let time pass and send what is to be sent.
    fn flush(&self) {
        let datagrams = {
            let mut core = self.core();
            core.update(self.start.elapsed().as_secs_f64());
            core.take_datagrams()
        };
        if let Some(socket) = self.socket.get() {
            for (address, bytes) in datagrams {
                // What cannot be sent is as good as lost on the way.
                let _ = socket.send_to(&bytes, address);
            }
        }
    }

    /// Receive until the endpoint is closed. A thread of its own answers
    /// even while the game loads or its window is dragged.
    fn run(&self) {
        let Some(socket) = self.socket.get() else {
            return;
        };
        let mut bytes = [0u8; 2048];
        let mut flushed = 0.0;
        loop {
            match socket.recv_from(&mut bytes) {
                Ok((length, address)) => {
                    let now = self.start.elapsed().as_secs_f64();
                    let mut core = self.core();
                    core.receive(address, &bytes[..length], now);
                    // Not every datagram of a flood is worth an answer.
                    if now - flushed < 0.002 {
                        continue;
                    }
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                // Windows tells here that an earlier datagram was refused.
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
            self.flush();
            flushed = self.start.elapsed().as_secs_f64();
            if self.core().is_over() {
                return;
            }
        }
    }
}

fn bind(address: SocketAddr) -> Result<UdpSocket> {
    let told = |error: std::io::Error| Error(error.to_string());
    let socket = UdpSocket::bind(address).map_err(told)?;
    socket
        .set_read_timeout(Some(Duration::from_millis(10)))
        .map_err(told)?;
    Ok(socket)
}

/// A server or a client. Dropping it says goodbye to the others.
pub struct Endpoint {
    shared: Arc<Shared>,
    server: bool,
}

impl Endpoint {
    fn start(core: Core, socket: Option<UdpSocket>, look: Option<String>) -> Result<Self> {
        let server = look.is_none();
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            socket: OnceLock::new(),
            start: Instant::now(),
        });
        if let Some(socket) = socket {
            let _ = shared.socket.set(socket);
        }
        let own = shared.clone();
        std::thread::Builder::new()
            .name("axiom-net".into())
            .spawn(move || {
                if let Some(name) = look {
                    // Finding a name may take seconds.
                    let found = find(&name);
                    let mut core = own.core();
                    match found {
                        Some((address, socket)) => {
                            core.call(address);
                            let _ = own.socket.set(socket);
                        }
                        None => core.nobody(),
                    }
                }
                own.run();
            })
            .map_err(|error| Error(error.to_string()))?;
        Ok(Self { shared, server })
    }

    /// Wait for clients of the same `game` on a UDP port (0: any free one).
    pub fn host(port: u16, game: &str, options: Options) -> Result<Self> {
        options.validate()?;
        let socket = bind(SocketAddr::from(([0, 0, 0, 0], port)))
            .map_err(|error| Error(format!("port {port}: {error}")))?;
        Self::start(Core::server(game, options), Some(socket), None)
    }

    /// Go to a server, "192.168.0.5:7777" or "play.example.com:7777". The
    /// answer comes as an event.
    pub fn connect(address: &str, game: &str, options: Options) -> Result<Self> {
        options.validate()?;
        let port = address
            .rsplit_once(':')
            .map(|(_, port)| port.parse::<u16>());
        if address.len() > 256 || !matches!(port, Some(Ok(1..))) {
            return Err(Error(
                "an address is a name and a port: 192.168.0.5:7777".into(),
            ));
        }
        Self::start(Core::client(game, options), None, Some(address.to_owned()))
    }

    pub fn is_server(&self) -> bool {
        self.server
    }

    /// The port of this computer that is used, once there is one.
    pub fn port(&self) -> Option<u16> {
        let socket = self.shared.socket.get()?;
        Some(socket.local_addr().ok()?.port())
    }

    /// Those connected now, smallest first.
    pub fn peers(&self) -> Vec<u32> {
        self.shared.core().peers()
    }

    /// Milliseconds there and back.
    pub fn ping(&self, peer: u32) -> Option<f32> {
        self.shared.core().ping(peer)
    }

    /// Send a message. False: the peer is not connected, or more waits for
    /// it than it takes (a fast message is lost then).
    pub fn send(&self, peer: u32, data: &[u8], fast: bool) -> Result<bool> {
        self.shared.core().send(peer, data, fast)
    }

    /// Say goodbye to a peer.
    pub fn disconnect(&self, peer: u32) {
        self.shared.core().disconnect(peer);
        self.shared.flush();
    }

    /// Send now what was given to `send`: once a tick.
    pub fn flush(&self) {
        self.shared.flush();
    }

    /// What happened since the last call, at most so many.
    pub fn take_events(&self, most: usize) -> Vec<Event> {
        self.shared.core().take_events(most)
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.shared.core().close();
        self.shared.flush();
    }
}

fn find(name: &str) -> Option<(SocketAddr, UdpSocket)> {
    let mut all: Vec<SocketAddr> = name.to_socket_addrs().ok()?.collect();
    // Servers listen on IPv4.
    all.sort_by_key(SocketAddr::is_ipv6);
    all.into_iter().find_map(|address| {
        let own = if address.is_ipv6() {
            SocketAddr::from(([0u16; 8], 0))
        } else {
            SocketAddr::from(([0, 0, 0, 0], 0))
        };
        Some((address, bind(own).ok()?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{what}: never");
    }

    #[test]
    fn real_sockets_carry_both_kinds_and_goodbyes() {
        let server = Endpoint::host(0, "Test", Options::default()).unwrap();
        let address = format!("127.0.0.1:{}", server.port().unwrap());
        let client = Endpoint::connect(&address, "Test", Options::default()).unwrap();
        until("connected", || client.peers() == [SERVER]);
        until("known", || server.peers() == [1]);
        assert_eq!(server.take_events(9), [Event::Connected(1)]);
        assert_eq!(client.take_events(9), [Event::Connected(SERVER)]);
        let long: Vec<u8> = (0..50_000u32).map(|at| (at * 7) as u8).collect();
        assert!(client.send(SERVER, &long, false).unwrap());
        assert!(client.send(SERVER, b"end", false).unwrap());
        assert!(server.send(1, b"fast", true).unwrap());
        client.flush();
        server.flush();
        let mut got = Vec::new();
        until("messages", || {
            got.extend(server.take_events(9));
            got.len() == 2
        });
        let message = |data: &[u8]| Event::Message {
            peer: 1,
            data: data.to_vec(),
            fast: false,
        };
        assert_eq!(got, [message(&long), message(b"end")]);
        let mut got = Vec::new();
        until("fast", || {
            got.extend(client.take_events(9));
            !got.is_empty()
        });
        assert_eq!(
            got,
            [Event::Message {
                peer: SERVER,
                data: b"fast".to_vec(),
                fast: true
            }]
        );
        until("ping", || client.ping(SERVER).is_some());
        drop(client);
        let mut got = Vec::new();
        until("goodbye", || {
            got.extend(server.take_events(9));
            !got.is_empty()
        });
        let reason = Reason::Left;
        assert_eq!(got, [Event::Disconnected { peer: 1, reason }]);
        assert!(!server.send(1, b"x", false).unwrap());
    }

    #[test]
    fn wrong_addresses_ports_and_options_are_told() {
        let options = Options::default();
        for address in ["", "example.com", "example.com:0", "example.com:99999"] {
            assert!(
                Endpoint::connect(address, "Test", options).is_err(),
                "{address}"
            );
        }
        let first = Endpoint::host(0, "Test", options).unwrap();
        let port = first.port().unwrap();
        let error = Endpoint::host(port, "Test", options).err().unwrap();
        assert!(error.to_string().contains(&port.to_string()), "{error}");
        for options in [
            Options {
                max_clients: 0,
                ..options
            },
            Options {
                max_message: MAX_MESSAGE + 1,
                ..options
            },
            Options {
                max_rate: 1,
                ..options
            },
            Options {
                max_messages: 0,
                ..options
            },
        ] {
            assert!(Endpoint::host(0, "Test", options).is_err());
        }
        let nobody = Endpoint::connect("no-such-name.invalid:7777", "Test", options).unwrap();
        let mut got = Vec::new();
        until("no answer", || {
            got.extend(nobody.take_events(9));
            !got.is_empty()
        });
        let (peer, reason) = (SERVER, Reason::NoAnswer);
        assert_eq!(got, [Event::Disconnected { peer, reason }]);
    }
}
