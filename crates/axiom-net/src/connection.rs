//! One connection that is open: parts of reliable messages with their
//! acknowledgements, fast messages, pings, and the limits on what comes in.
use crate::{Event, Options, Reason, MAX_FAST};
use std::collections::{BTreeMap, VecDeque};

/// Bytes of a reliable message in one datagram.
const PART: usize = 1100;
/// Bytes a datagram carries at most: less than any usual network takes.
const DATAGRAM: usize = 1200;
/// Parts on the way at once, at most and at least.
const WINDOW: u32 = 256;
const LEAST: f32 = 8.0;
/// Seconds of silence after which the peer is gone.
const SILENCE: f64 = 10.0;
const PING_EVERY: f64 = 0.5;
/// Bytes that may wait to be sent to a peer.
const WAITING: usize = 8 * 1024 * 1024;
const MAX_FAST_WAITING: usize = 1024;

const RELIABLE: u8 = 1;
const FAST: u8 = 2;
const ACK: u8 = 3;
const PING: u8 = 4;
const PONG: u8 = 5;

/// Reads numbers off the front of a datagram.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (front, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(front)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
}

/// So much a second, and a second's worth at once.
struct Allowance {
    rate: f64,
    left: f64,
    at: f64,
}

impl Allowance {
    fn new(rate: u32, now: f64) -> Self {
        let rate = f64::from(rate);
        Self {
            rate,
            left: rate,
            at: now,
        }
    }

    fn fill(&mut self, now: f64) {
        self.left = (self.left + (now - self.at).max(0.0) * self.rate).min(self.rate);
        self.at = now;
    }
}

struct Part {
    id: u32,
    last: bool,
    bytes: Vec<u8>,
    /// When it was sent last, and how often.
    sent: Option<f64>,
    times: u32,
    arrived: bool,
}

/// What the events may take before the game fetches them.
pub(crate) struct Inbox<'a> {
    pub events: &'a mut VecDeque<Event>,
    pub bytes: &'a mut usize,
}

const INBOX_BYTES: usize = 16 * 1024 * 1024;
const INBOX_EVENTS: usize = 16_384;

impl Inbox<'_> {
    fn has_room(&self) -> bool {
        *self.bytes < INBOX_BYTES && self.events.len() < INBOX_EVENTS
    }

    fn message(&mut self, peer: u32, data: Vec<u8>, fast: bool) {
        *self.bytes += data.len();
        self.events.push_back(Event::Message { peer, data, fast });
    }
}

pub(crate) struct Connection {
    max_message: usize,
    /// Reliable parts not acknowledged yet, oldest first.
    parts: VecDeque<Part>,
    waiting: usize,
    next_part: u32,
    window: f32,
    /// When the window was made smaller last.
    slowed: f64,
    fast: VecDeque<Vec<u8>>,
    next_fast: u32,
    /// The next part to hand over, and those that came before their turn.
    wanted: u32,
    early: BTreeMap<u32, (bool, Vec<u8>)>,
    message: Vec<u8>,
    ack: bool,
    /// The newest fast message and which of the 64 before it came.
    newest: Option<u32>,
    seen: u64,
    heard: f64,
    pinged: f64,
    pong: Option<u32>,
    trip: Option<f64>,
    spread: f64,
    bytes_in: Allowance,
    messages_in: Allowance,
}

impl Connection {
    pub fn new(options: &Options, now: f64) -> Self {
        Self {
            max_message: options.max_message,
            parts: VecDeque::new(),
            waiting: 0,
            next_part: 0,
            window: 32.0,
            slowed: now,
            fast: VecDeque::new(),
            next_fast: 0,
            wanted: 0,
            early: BTreeMap::new(),
            message: Vec::new(),
            ack: false,
            newest: None,
            seen: 0,
            heard: now,
            pinged: now - PING_EVERY,
            pong: None,
            trip: None,
            spread: 0.0,
            bytes_in: Allowance::new(options.max_rate, now),
            messages_in: Allowance::new(options.max_messages, now),
        }
    }

    pub fn ping(&self) -> Option<f32> {
        self.trip.map(|seconds| (seconds * 1000.0) as f32)
    }

    pub fn is_silent(&self, now: f64) -> bool {
        now - self.heard > SILENCE
    }

    /// Queue a message. False when too much waits already.
    pub fn send(&mut self, data: &[u8], fast: bool) -> bool {
        if fast {
            debug_assert!(data.len() <= MAX_FAST);
            if self.fast.len() >= MAX_FAST_WAITING {
                return false;
            }
            self.fast.push_back(data.to_vec());
            return true;
        }
        if self.waiting + data.len() > WAITING {
            return false;
        }
        let count = data.len().div_ceil(PART).max(1);
        for at in 0..count {
            let bytes = &data[at * PART..data.len().min((at + 1) * PART)];
            self.waiting += bytes.len();
            self.parts.push_back(Part {
                id: self.next_part,
                last: at + 1 == count,
                bytes: bytes.to_vec(),
                sent: None,
                times: 0,
                arrived: false,
            });
            self.next_part = self.next_part.wrapping_add(1);
        }
        true
    }

    /// Take the inside of a datagram of this peer. An error ends the
    /// connection.
    pub fn receive(
        &mut self,
        peer: u32,
        bytes: &[u8],
        now: f64,
        inbox: &mut Inbox<'_>,
    ) -> Result<(), Reason> {
        self.heard = now;
        self.bytes_in.fill(now);
        self.messages_in.fill(now);
        if self.bytes_in.left < bytes.len() as f64 {
            return Ok(());
        }
        self.bytes_in.left -= bytes.len() as f64;
        let mut reader = Reader(bytes);
        while let Some(kind) = reader.u8() {
            self.frame(peer, kind, &mut reader, now, inbox)
                .ok_or(Reason::BadMessage)??;
        }
        Ok(())
    }

    /// One frame; `None` when it is cut short or unknown.
    fn frame(
        &mut self,
        peer: u32,
        kind: u8,
        reader: &mut Reader<'_>,
        now: f64,
        inbox: &mut Inbox<'_>,
    ) -> Option<Result<(), Reason>> {
        match kind {
            RELIABLE => {
                let (id, last, length) = (reader.u32()?, reader.u8()?, reader.u16()?);
                let bytes = reader.bytes(usize::from(length))?;
                if last > 1 || bytes.len() > PART {
                    return None;
                }
                return Some(self.part(peer, id, last == 1, bytes, inbox));
            }
            FAST => {
                let (id, length) = (reader.u32()?, reader.u16()?);
                let bytes = reader.bytes(usize::from(length))?;
                if bytes.len() > MAX_FAST {
                    return None;
                }
                if self.is_new(id) && inbox.has_room() && self.counts() {
                    inbox.message(peer, bytes.to_vec(), true);
                }
            }
            ACK => {
                let (wanted, others) = (reader.u32()?, reader.u64()?);
                self.acknowledged(wanted, others);
            }
            PING => self.pong = Some(reader.u32()?),
            PONG => {
                let sent = reader.u32()?;
                let trip = f64::from(milliseconds(now).wrapping_sub(sent)) / 1000.0;
                // A made-up time tells nothing.
                if trip <= SILENCE {
                    let before = self.trip.unwrap_or(trip);
                    self.spread += ((trip - before).abs() - self.spread) * 0.25;
                    self.trip = Some(before + (trip - before) * 0.125);
                }
            }
            _ => return None,
        }
        Some(Ok(()))
    }

    /// Whether one more message is within the rate.
    fn counts(&mut self) -> bool {
        if self.messages_in.left < 1.0 {
            return false;
        }
        self.messages_in.left -= 1.0;
        true
    }

    fn is_new(&mut self, id: u32) -> bool {
        let Some(newest) = self.newest else {
            self.newest = Some(id);
            return true;
        };
        let ahead = id.wrapping_sub(newest);
        if ahead == 0 {
            return false;
        }
        if ahead < u32::MAX / 2 {
            // Bit 0 is the one just before the newest.
            self.seen = match ahead {
                1..=63 => (self.seen << ahead) | (1 << (ahead - 1)),
                64 => 1 << 63,
                _ => 0,
            };
            self.newest = Some(id);
            return true;
        }
        let behind = newest.wrapping_sub(id);
        if behind > 64 || self.seen & (1 << (behind - 1)) != 0 {
            return false;
        }
        self.seen |= 1 << (behind - 1);
        true
    }

    fn part(
        &mut self,
        peer: u32,
        id: u32,
        last: bool,
        bytes: &[u8],
        inbox: &mut Inbox<'_>,
    ) -> Result<(), Reason> {
        // An old one is acknowledged again: the answer was lost.
        self.ack = true;
        let ahead = id.wrapping_sub(self.wanted);
        if ahead >= WINDOW || self.early.contains_key(&id) {
            return Ok(());
        }
        if !inbox.has_room() || !self.counts() {
            return Ok(());
        }
        self.early.insert(id, (last, bytes.to_vec()));
        while let Some((last, bytes)) = self.early.remove(&self.wanted) {
            self.wanted = self.wanted.wrapping_add(1);
            if self.message.len() + bytes.len() > self.max_message {
                return Err(Reason::BadMessage);
            }
            self.message.extend(bytes);
            if last {
                inbox.message(peer, std::mem::take(&mut self.message), false);
            }
        }
        Ok(())
    }

    fn acknowledged(&mut self, wanted: u32, others: u64) {
        let Some(first) = self.parts.front().map(|part| part.id) else {
            return;
        };
        let done = wanted.wrapping_sub(first);
        // Nobody can have what was not sent.
        let sent = self.parts.iter().take_while(|part| part.sent.is_some());
        if done > sent.count() as u32 {
            return;
        }
        for part in self.parts.iter_mut().take(done as usize + 65) {
            let ahead = part.id.wrapping_sub(wanted);
            let there = ahead > u32::MAX / 2
                || (1..=64).contains(&ahead) && others & (1 << (ahead - 1)) != 0;
            if there && part.sent.is_some() && !part.arrived {
                part.arrived = true;
                self.window = (self.window + 1.0 / self.window.max(1.0) * 4.0).min(WINDOW as f32);
            }
        }
        while self.parts.front().is_some_and(|part| part.arrived) {
            if let Some(part) = self.parts.pop_front() {
                self.waiting -= part.bytes.len();
            }
        }
    }

    /// Everything to be sent now, as the insides of datagrams.
    pub fn datagrams(&mut self, now: f64) -> Vec<Vec<u8>> {
        let mut out = Datagrams::default();
        if std::mem::take(&mut self.ack) {
            let mut others = 0u64;
            for &id in self.early.keys() {
                let ahead = id.wrapping_sub(self.wanted);
                if (1..=64).contains(&ahead) {
                    others |= 1 << (ahead - 1);
                }
            }
            let frame = out.room(13);
            frame.push(ACK);
            frame.extend(self.wanted.to_le_bytes());
            frame.extend(others.to_le_bytes());
        }
        if let Some(sent) = self.pong.take() {
            let frame = out.room(5);
            frame.push(PONG);
            frame.extend(sent.to_le_bytes());
        }
        if now - self.pinged >= PING_EVERY {
            self.pinged = now;
            let frame = out.room(5);
            frame.push(PING);
            frame.extend(milliseconds(now).to_le_bytes());
        }
        for bytes in self.fast.drain(..) {
            let frame = out.room(7 + bytes.len());
            frame.push(FAST);
            frame.extend(self.next_fast.to_le_bytes());
            frame.extend((bytes.len() as u16).to_le_bytes());
            frame.extend(bytes);
            self.next_fast = self.next_fast.wrapping_add(1);
        }
        let trip = self.trip.unwrap_or(0.2);
        let patience = (trip + 4.0 * self.spread + 0.03).clamp(0.05, 1.0);
        let mut lost = false;
        for part in self.parts.iter_mut().take(self.window as usize) {
            let due = part.sent.is_none_or(|sent| {
                now - sent > patience * f64::from(1u32 << (part.times - 1).min(2))
            });
            if part.arrived || !due {
                continue;
            }
            lost |= part.sent.is_some();
            part.sent = Some(now);
            part.times += 1;
            let frame = out.room(8 + part.bytes.len());
            frame.push(RELIABLE);
            frame.extend(part.id.to_le_bytes());
            frame.push(u8::from(part.last));
            frame.extend((part.bytes.len() as u16).to_le_bytes());
            frame.extend(&part.bytes);
        }
        // Lost parts mean that the way is full: send less at once.
        if lost && now - self.slowed > patience {
            self.slowed = now;
            self.window = (self.window * 0.5).max(LEAST);
        }
        out.0
    }
}

#[derive(Default)]
struct Datagrams(Vec<Vec<u8>>);

impl Datagrams {
    /// The datagram the next `length` bytes go into.
    fn room(&mut self, length: usize) -> &mut Vec<u8> {
        let fits = self
            .0
            .last()
            .is_some_and(|last| last.len() + length <= DATAGRAM);
        if !fits {
            self.0.push(Vec::with_capacity(DATAGRAM));
        }
        self.0.last_mut().expect("just pushed")
    }
}

fn milliseconds(now: f64) -> u32 {
    (now * 1000.0) as u64 as u32
}
