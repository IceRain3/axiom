//! A server or a client without a socket or a clock: datagrams go in and
//! come out, the time is given. Tests lose, double and mix datagrams here.
use crate::connection::{Connection, Inbox, Reader};
use crate::{Event, Options, Reason, MAX_FAST, SERVER};
use axiom_core::{Error, Result};
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, VecDeque};
use std::hash::BuildHasher;
use std::net::SocketAddr;

/// The protocol and its version.
const MAGIC: u32 = 0x3154_4e41;
const HELLO: u8 = 1;
const CHALLENGE: u8 = 2;
const ANSWER: u8 = 3;
const WELCOME: u8 = 4;
const REFUSED: u8 = 5;
const DATA: u8 = 6;
const BYE: u8 = 7;
/// A hello is longer than its answer, so that nobody uses servers to flood
/// others.
const HELLO_LENGTH: usize = 64;
const KNOCK_EVERY: f64 = 0.25;
const KNOCK_FOR: f64 = 5.0;
/// Seconds a challenge may be answered, at least.
const FRESH: f64 = 10.0;

struct Peer {
    address: SocketAddr,
    /// The number every datagram of the connection carries.
    key: u64,
    /// What the client called itself with.
    salt: u64,
    connection: Connection,
}

/// A client on its way in.
struct Knock {
    server: SocketAddr,
    salt: u64,
    token: Option<u64>,
    began: Option<f64>,
    last: f64,
}

enum Role {
    Server,
    /// Waiting for the address, knocking, or in (or gone).
    Client(Option<Knock>),
}

pub(crate) struct Core {
    role: Role,
    game: u64,
    options: Options,
    /// Nobody outside can guess what it makes.
    secret: RandomState,
    count: u64,
    peers: BTreeMap<u32, Peer>,
    next_peer: u32,
    events: VecDeque<Event>,
    event_bytes: usize,
    out: Vec<(SocketAddr, Vec<u8>)>,
    closed: bool,
}

/// The same everywhere, unlike the hashes of the standard library.
fn game_number(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Core {
    fn new(role: Role, game: &str, options: Options) -> Self {
        Self {
            role,
            game: game_number(game),
            options,
            secret: RandomState::new(),
            count: 0,
            peers: BTreeMap::new(),
            next_peer: 1,
            events: VecDeque::new(),
            event_bytes: 0,
            out: Vec::new(),
            closed: false,
        }
    }

    pub fn server(game: &str, options: Options) -> Self {
        Self::new(Role::Server, game, options)
    }

    pub fn client(game: &str, options: Options) -> Self {
        Self::new(Role::Client(None), game, options)
    }

    fn random(&mut self) -> u64 {
        self.count += 1;
        self.secret.hash_one(("number", self.count))
    }

    /// Knock at a server.
    pub fn call(&mut self, server: SocketAddr) {
        if self.closed {
            return;
        }
        let salt = self.random();
        self.role = Role::Client(Some(Knock {
            server,
            salt,
            token: None,
            began: None,
            last: f64::NEG_INFINITY,
        }));
    }

    /// There is no such address.
    pub fn nobody(&mut self) {
        if !self.closed {
            self.refused(Reason::NoAnswer);
        }
    }

    fn refused(&mut self, reason: Reason) {
        self.role = Role::Client(None);
        self.closed = true;
        self.events.push_back(Event::Disconnected {
            peer: SERVER,
            reason,
        });
    }

    /// Nothing will come or go any more.
    pub fn is_over(&self) -> bool {
        self.closed
    }

    pub fn peers(&self) -> Vec<u32> {
        self.peers.keys().copied().collect()
    }

    pub fn ping(&self, peer: u32) -> Option<f32> {
        self.peers.get(&peer)?.connection.ping()
    }

    pub fn send(&mut self, peer: u32, data: &[u8], fast: bool) -> Result<bool> {
        let most = if fast {
            MAX_FAST
        } else {
            self.options.max_message
        };
        if data.len() > most {
            return Err(Error(format!(
                "a message of {} bytes is over the limit of {most}",
                data.len()
            )));
        }
        let peer = self.peers.get_mut(&peer);
        Ok(peer.is_some_and(|peer| peer.connection.send(data, fast)))
    }

    fn bye(&mut self, address: SocketAddr, key: u64, reason: Reason) {
        let mut bytes = vec![BYE];
        bytes.extend(key.to_le_bytes());
        bytes.push(reason.code());
        // It may get lost; silence tells the same later.
        for _ in 0..3 {
            self.out.push((address, bytes.clone()));
        }
    }

    /// A connection ends; `tell`: the other side does not know yet.
    fn end(&mut self, id: u32, reason: Reason, tell: Option<Reason>) {
        let Some(peer) = self.peers.remove(&id) else {
            return;
        };
        if let Some(reason) = tell {
            self.bye(peer.address, peer.key, reason);
        }
        self.events
            .push_back(Event::Disconnected { peer: id, reason });
        if matches!(self.role, Role::Client(_)) {
            self.closed = true;
        }
    }

    pub fn disconnect(&mut self, peer: u32) {
        let told = match self.role {
            Role::Server => Reason::Kicked,
            Role::Client(_) => Reason::Left,
        };
        self.end(peer, told, Some(told));
    }

    /// Say goodbye to all.
    pub fn close(&mut self) {
        for (_, peer) in std::mem::take(&mut self.peers) {
            self.bye(peer.address, peer.key, Reason::Left);
        }
        self.closed = true;
    }

    pub fn take_events(&mut self, most: usize) -> Vec<Event> {
        let count = most.min(self.events.len());
        let events: Vec<Event> = self.events.drain(..count).collect();
        for event in &events {
            if let Event::Message { data, .. } = event {
                self.event_bytes -= data.len();
            }
        }
        events
    }

    pub fn take_datagrams(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        std::mem::take(&mut self.out)
    }

    /// Let time pass: ask again, give up, fill datagrams.
    pub fn update(&mut self, now: f64) {
        if self.closed {
            return;
        }
        if let Role::Client(Some(knock)) = &mut self.role {
            let began = *knock.began.get_or_insert(now);
            if now - began > KNOCK_FOR {
                self.refused(Reason::NoAnswer);
                return;
            }
            if now - knock.last >= KNOCK_EVERY {
                knock.last = now;
                let mut bytes = vec![if knock.token.is_some() { ANSWER } else { HELLO }];
                bytes.extend(MAGIC.to_le_bytes());
                bytes.extend(self.game.to_le_bytes());
                bytes.extend(knock.salt.to_le_bytes());
                bytes.extend(knock.token.unwrap_or(0).to_le_bytes());
                bytes.resize(HELLO_LENGTH, 0);
                self.out.push((knock.server, bytes));
            }
        }
        let silent: Vec<u32> = self
            .peers
            .iter()
            .filter(|(_, peer)| peer.connection.is_silent(now))
            .map(|(id, _)| *id)
            .collect();
        for id in silent {
            self.end(id, Reason::Silence, Some(Reason::Silence));
        }
        for peer in self.peers.values_mut() {
            for inside in peer.connection.datagrams(now) {
                let mut bytes = Vec::with_capacity(9 + inside.len());
                bytes.push(DATA);
                bytes.extend(peer.key.to_le_bytes());
                bytes.extend(inside);
                self.out.push((peer.address, bytes));
            }
        }
    }

    pub fn receive(&mut self, from: SocketAddr, bytes: &[u8], now: f64) {
        // What makes no sense is not answered and changes nothing.
        let _ = self.take(from, &mut Reader(bytes), now);
    }

    fn take(&mut self, from: SocketAddr, reader: &mut Reader<'_>, now: f64) -> Option<()> {
        if self.closed {
            return None;
        }
        let whole = reader.0.len();
        match (reader.u8()?, &mut self.role) {
            (kind @ (HELLO | ANSWER), Role::Server) if whole == HELLO_LENGTH => {
                let (magic, game) = (reader.u32()?, reader.u64()?);
                let (salt, token) = (reader.u64()?, reader.u64()?);
                if magic != MAGIC || game != self.game {
                    self.refuse(from, salt, Reason::OtherGame);
                    return None;
                }
                let secret = &self.secret;
                let token_at = |slot: u64| secret.hash_one((from, salt, slot));
                let slot = (now / FRESH) as u64;
                if kind == HELLO {
                    let mut bytes = vec![CHALLENGE];
                    bytes.extend(salt.to_le_bytes());
                    bytes.extend(token_at(slot).to_le_bytes());
                    self.out.push((from, bytes));
                    return Some(());
                }
                if token != token_at(slot) && token != token_at(slot.saturating_sub(1)) {
                    return None;
                }
                self.enter(from, salt, now);
            }
            (CHALLENGE, Role::Client(Some(knock))) if from == knock.server => {
                let (salt, token) = (reader.u64()?, reader.u64()?);
                if salt == knock.salt && knock.token.is_none() {
                    knock.token = Some(token);
                    knock.last = f64::NEG_INFINITY;
                }
            }
            (WELCOME, Role::Client(Some(knock))) if from == knock.server => {
                let (salt, key) = (reader.u64()?, reader.u64()?);
                if salt != knock.salt {
                    return None;
                }
                self.role = Role::Client(None);
                self.join(SERVER, from, salt, key, now);
            }
            (REFUSED, Role::Client(Some(knock))) if from == knock.server => {
                let (salt, reason) = (reader.u64()?, reader.u8()?);
                if salt == knock.salt {
                    self.refused(Reason::of(reason));
                }
            }
            (kind @ (DATA | BYE), _) => {
                let key = reader.u64()?;
                let known = |(_, peer): &(&u32, &mut Peer)| peer.key == key && peer.address == from;
                let (&id, peer) = self.peers.iter_mut().find(known)?;
                if kind == BYE {
                    let reason = Reason::of(reader.u8()?);
                    self.end(id, reason, None);
                    return Some(());
                }
                let mut inbox = Inbox {
                    events: &mut self.events,
                    bytes: &mut self.event_bytes,
                };
                let taken = peer.connection.receive(id, reader.0, now, &mut inbox);
                if let Err(reason) = taken {
                    self.end(id, reason, Some(reason));
                }
            }
            _ => return None,
        }
        Some(())
    }

    fn refuse(&mut self, from: SocketAddr, salt: u64, reason: Reason) {
        let mut bytes = vec![REFUSED];
        bytes.extend(salt.to_le_bytes());
        bytes.push(reason.code());
        self.out.push((from, bytes));
    }

    /// A client that proved its address comes in, or hears again that it
    /// did.
    fn enter(&mut self, from: SocketAddr, salt: u64, now: f64) {
        let known = |peer: &&Peer| peer.address == from && peer.salt == salt;
        let key = match self.peers.values().find(known) {
            Some(peer) => peer.key,
            None => {
                if self.peers.len() >= self.options.max_clients {
                    self.refuse(from, salt, Reason::Full);
                    return;
                }
                let (id, key) = (self.next_peer, self.random());
                self.next_peer += 1;
                self.join(id, from, salt, key, now);
                key
            }
        };
        let mut bytes = vec![WELCOME];
        bytes.extend(salt.to_le_bytes());
        bytes.extend(key.to_le_bytes());
        self.out.push((from, bytes));
    }

    fn join(&mut self, id: u32, address: SocketAddr, salt: u64, key: u64, now: f64) {
        let connection = Connection::new(&self.options, now);
        self.peers.insert(
            id,
            Peer {
                address,
                key,
                salt,
                connection,
            },
        );
        self.events.push_back(Event::Connected(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A network that loses, doubles and delays datagrams, the same way
    /// every time.
    struct Wire {
        ends: Vec<(SocketAddr, Core)>,
        travelling: Vec<(f64, SocketAddr, SocketAddr, Vec<u8>)>,
        dice: u32,
        /// Of 100.
        loss: u32,
        now: f64,
    }

    fn address(last: u8) -> SocketAddr {
        SocketAddr::from(([10, 0, 0, last], 7777))
    }

    impl Wire {
        fn new(loss: u32, cores: Vec<Core>) -> Self {
            let ends = cores.into_iter().enumerate();
            let mut wire = Self {
                ends: ends.map(|(at, core)| (address(at as u8), core)).collect(),
                travelling: Vec::new(),
                dice: 7,
                loss,
                now: 0.0,
            };
            for (_, core) in &mut wire.ends[1..] {
                core.call(address(0));
            }
            wire
        }

        fn roll(&mut self, sides: u32) -> u32 {
            self.dice = self.dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (self.dice >> 16) % sides
        }

        fn run(&mut self, seconds: f64) {
            let end = self.now + seconds;
            while self.now < end {
                self.now += 1.0 / 60.0;
                for at in 0..self.ends.len() {
                    let (from, core) = &mut self.ends[at];
                    core.update(self.now);
                    let (from, out) = (*from, core.take_datagrams());
                    for (to, bytes) in out {
                        assert!(bytes.len() <= 1300, "{}", bytes.len());
                        let copies = 1 + u32::from(self.loss > 0 && self.roll(10) == 0);
                        for _ in 0..copies {
                            if self.roll(100) >= self.loss {
                                let late = f64::from(self.roll(60)) / 1000.0;
                                let bytes = bytes.clone();
                                self.travelling.push((self.now + late, from, to, bytes));
                            }
                        }
                    }
                }
                let due = std::mem::take(&mut self.travelling);
                let (due, later) = due.into_iter().partition(|(at, ..)| *at <= self.now);
                self.travelling = later;
                for (_, from, to, bytes) in due {
                    if let Some((_, core)) = self.ends.iter_mut().find(|(own, _)| *own == to) {
                        core.receive(from, &bytes, self.now);
                    }
                }
            }
        }

        fn events(&mut self, end: usize) -> Vec<Event> {
            self.ends[end].1.take_events(usize::MAX)
        }
    }

    fn pair(loss: u32, options: Options) -> Wire {
        let mut wire = Wire::new(
            loss,
            vec![Core::server("Game", options), Core::client("Game", options)],
        );
        wire.run(2.0);
        assert_eq!(wire.events(0), [Event::Connected(1)]);
        assert_eq!(wire.events(1), [Event::Connected(SERVER)]);
        wire
    }

    #[test]
    fn reliable_messages_come_whole_and_in_order_over_a_bad_line() {
        for loss in [0, 10, 30] {
            let mut wire = pair(loss, Options::default());
            let messages: Vec<Vec<u8>> = (0..60usize)
                .map(|at| {
                    (0..at * at * 10)
                        .map(|byte| (byte * 31 + at) as u8)
                        .collect()
                })
                .collect();
            for message in &messages {
                assert!(wire.ends[1].1.send(SERVER, message, false).unwrap());
                assert!(wire.ends[0].1.send(1, message, false).unwrap());
            }
            wire.run(60.0);
            for (end, from) in [(0, 1), (1, SERVER)] {
                let got: Vec<Vec<u8>> = wire
                    .events(end)
                    .into_iter()
                    .map(|event| match event {
                        Event::Message { peer, data, fast } => {
                            assert!(peer == from && !fast);
                            data
                        }
                        other => panic!("loss {loss}: {other:?}"),
                    })
                    .collect();
                assert_eq!(got.len(), 60, "loss {loss}");
                assert!(got == messages, "loss {loss}");
            }
            let ping = wire.ends[1].1.ping(SERVER).unwrap();
            assert!((10.0..200.0).contains(&ping), "{ping}");
        }
    }

    #[test]
    fn fast_messages_come_once_or_not_at_all() {
        let mut wire = pair(20, Options::default());
        for at in 0..500u16 {
            let bytes = at.to_le_bytes();
            assert!(wire.ends[1].1.send(SERVER, &bytes, true).unwrap());
            wire.run(0.01);
        }
        wire.run(1.0);
        let mut got: Vec<Vec<u8>> = wire
            .events(0)
            .into_iter()
            .map(|event| match event {
                Event::Message { data, fast, .. } if fast => data,
                other => panic!("{other:?}"),
            })
            .collect();
        let count = got.len();
        assert!((300..500).contains(&count), "{count}");
        got.sort();
        got.dedup();
        assert_eq!(got.len(), count, "one came twice");
    }

    #[test]
    fn strangers_full_servers_and_silence_are_told() {
        let options = Options {
            max_clients: 1,
            ..Options::default()
        };
        let mut wire = Wire::new(
            0,
            vec![
                Core::server("Game", options),
                Core::client("Game", options),
                Core::client("Other", options),
            ],
        );
        wire.run(1.0);
        let gone = |reason| {
            [Event::Disconnected {
                peer: SERVER,
                reason,
            }]
        };
        assert_eq!(wire.events(1), [Event::Connected(SERVER)]);
        assert_eq!(wire.events(2), gone(Reason::OtherGame));
        let mut late = Core::client("Game", options);
        late.call(address(0));
        wire.ends.push((address(3), late));
        wire.run(1.0);
        assert_eq!(wire.events(3), gone(Reason::Full));
        // Nobody at the address.
        let mut lost = Core::client("Game", options);
        lost.call(address(99));
        wire.ends.push((address(4), lost));
        wire.run(6.0);
        assert_eq!(wire.events(4), gone(Reason::NoAnswer));
        // Sent away, then room for another.
        assert_eq!(wire.events(0), [Event::Connected(1)]);
        wire.ends[0].1.disconnect(1);
        wire.run(0.5);
        assert_eq!(wire.events(1), gone(Reason::Kicked));
        let mut next = Core::client("Game", options);
        next.call(address(0));
        wire.ends[1].1 = next;
        wire.run(1.0);
        wire.loss = 100;
        wire.run(11.0);
        assert_eq!(
            wire.events(1),
            [
                Event::Connected(SERVER),
                Event::Disconnected {
                    peer: SERVER,
                    reason: Reason::Silence
                }
            ]
        );
        assert_eq!(
            wire.events(0).last().unwrap(),
            &Event::Disconnected {
                peer: 2,
                reason: Reason::Silence
            }
        );
    }

    #[test]
    fn a_flood_and_a_message_too_long_do_not_get_through() {
        let options = Options {
            max_messages: 100,
            max_message: 5000,
            ..Options::default()
        };
        let mut wire = Wire::new(
            0,
            vec![
                Core::server("Game", options),
                Core::client("Game", Options::default()),
            ],
        );
        wire.run(1.0);
        wire.events(0);
        for _ in 0..200 {
            for _ in 0..50 {
                wire.ends[1].1.send(SERVER, b"spam", true).unwrap();
            }
            wire.run(0.01);
        }
        let got = wire.events(0).len();
        assert!((100..600).contains(&got), "{got} of 10000");
        assert_eq!(wire.ends[0].1.peers(), [1]);
        assert!(wire.ends[0].1.send(1, &[0; 5001], false).is_err());
        assert!(wire.ends[0].1.send(1, &[0; MAX_FAST + 1], true).is_err());
        wire.run(0.5);
        wire.events(0);
        wire.ends[1].1.send(SERVER, &[1; 6000], false).unwrap();
        wire.run(2.0);
        let reason = Reason::BadMessage;
        assert_eq!(wire.events(0), [Event::Disconnected { peer: 1, reason }]);
        assert!(wire.ends[0].1.peers().is_empty());
    }

    #[test]
    fn made_up_datagrams_change_nothing() {
        let mut wire = pair(0, Options::default());
        let key = wire.ends[0].1.peers[&1].key;
        let mut dice = 1u64;
        let mut next = || {
            dice = dice
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (dice >> 33) as u8
        };
        for round in 0..20_000usize {
            let mut bytes: Vec<u8> = (0..round % 90).map(|_| next()).collect();
            if let Some(kind) = bytes.first_mut() {
                *kind %= 9;
            }
            wire.ends[0].1.receive(address(50), &bytes, wire.now);
            // The right number from a wrong address, and the other way round.
            let mut stolen = vec![DATA];
            stolen.extend(key.to_le_bytes());
            stolen.extend(&bytes);
            wire.ends[0].1.receive(address(50), &stolen, wire.now);
            stolen[1] ^= 1;
            wire.ends[0].1.receive(address(1), &stolen, wire.now);
        }
        // Not one of them was let in, and little was answered.
        let core = &mut wire.ends[0].1;
        assert_eq!(core.peers(), [1]);
        assert!(core.take_events(9).is_empty());
        let answered: usize = core
            .take_datagrams()
            .iter()
            .map(|(_, bytes)| bytes.len())
            .sum();
        assert!(answered < 20_000 * 45, "{answered}");
        // Nonsense from the client itself ends its connection only.
        let mut bad = vec![DATA];
        bad.extend(key.to_le_bytes());
        bad.extend([99, 1, 2]);
        core.receive(address(1), &bad, wire.now);
        let reason = Reason::BadMessage;
        assert_eq!(
            core.take_events(9),
            [Event::Disconnected { peer: 1, reason }]
        );
    }

    #[test]
    fn a_challenge_belongs_to_one_address_and_grows_old() {
        let mut server = Core::server("Game", Options::default());
        let mut client = Core::client("Game", Options::default());
        client.call(address(0));
        client.update(0.0);
        let hello = client.take_datagrams().remove(0).1;
        server.receive(address(1), &hello, 0.0);
        let challenge = server.take_datagrams().remove(0).1;
        assert!(challenge.len() < hello.len());
        client.receive(address(0), &challenge, 0.0);
        client.update(0.0);
        let answer = client.take_datagrams().remove(0).1;
        server.receive(address(2), &answer, 0.0);
        server.receive(address(1), &answer, 100.0);
        assert!(server.peers().is_empty());
        server.receive(address(1), &answer, 5.0);
        // Twice: the welcome was lost.
        server.receive(address(1), &answer, 5.0);
        assert_eq!(server.peers(), [1]);
    }
}
