//! Lists of plain numbers: bytes, whole numbers and floats. A script, a mesh
//! and a game module hand them to each other as they are, without going
//! through the values one by one. Copies of a [`Buffer`] share its content.
use axiom_core::{Error, Result};
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Most values in one buffer.
pub const MAX_VALUES: usize = 16 * 1024 * 1024;
/// Most bytes that the buffers and meshes of a game take together, unless
/// the project says otherwise.
pub const MAX_MEMORY: usize = 512 * 1024 * 1024;

#[derive(Debug)]
struct Counted {
    used: AtomicUsize,
    most: AtomicUsize,
    /// It was told that little is left.
    warned: AtomicBool,
    /// Meshes there was no room for, to be told.
    refused: Mutex<Vec<String>>,
}

/// The bytes that the buffers and meshes of one game take.
#[derive(Clone, Debug)]
pub struct Memory(Arc<Counted>);

impl Default for Memory {
    fn default() -> Self {
        Self(Arc::new(Counted {
            used: AtomicUsize::new(0),
            most: AtomicUsize::new(MAX_MEMORY),
            warned: AtomicBool::new(false),
            refused: Mutex::default(),
        }))
    }
}

/// How an error for want of room begins.
const FULL: &str = "the lists and meshes of the game take more than";

impl Memory {
    pub fn used(&self) -> usize {
        self.0.used.load(Ordering::Relaxed)
    }

    /// Most bytes there may be.
    pub fn limit(&self) -> usize {
        self.0.most.load(Ordering::Relaxed)
    }

    /// What is there stays, also when it is more.
    pub fn set_limit(&self, bytes: usize) {
        self.0.most.store(bytes, Ordering::Relaxed);
    }

    /// Room for `bytes`, given back when the result is dropped.
    pub fn take(&self, bytes: usize) -> Result<Room> {
        let mut room = Room {
            memory: self.clone(),
            bytes: 0,
        };
        room.resize(bytes)?;
        Ok(room)
    }

    /// A thing that found no room is left out and told of; other errors go
    /// on.
    pub(crate) fn without<T>(&self, what: &str, result: Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.0.starts_with(FULL) => {
                let mut refused = self
                    .0
                    .refused
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if refused.len() < 4 {
                    refused.push(format!("{what} is left out: {error}"));
                }
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn take_refused(&self) -> Vec<String> {
        let mut refused = self
            .0
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut refused)
    }

    /// A warning, once each time four fifths are taken.
    pub(crate) fn warning(&self) -> Option<String> {
        let (used, most) = (self.used(), self.limit());
        if used < most / 10 * 7 {
            self.0.warned.store(false, Ordering::Relaxed);
        }
        if used < most / 10 * 8 || self.0.warned.swap(true, Ordering::Relaxed) {
            return None;
        }
        Some(format!(
            "the lists and meshes of the game take {} of {} MiB; free those that are not needed or raise the limit in File › Build settings",
            used >> 20,
            most >> 20
        ))
    }
}

/// A part of the game's [`Memory`].
#[derive(Debug)]
pub struct Room {
    memory: Memory,
    bytes: usize,
}

impl Room {
    pub(crate) fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn resize(&mut self, bytes: usize) -> Result<()> {
        let used = &self.memory.0.used;
        if bytes > self.bytes {
            let more = bytes - self.bytes;
            let before = used.fetch_add(more, Ordering::Relaxed);
            let most = self.memory.limit();
            if before.saturating_add(more) > most {
                used.fetch_sub(more, Ordering::Relaxed);
                return Err(Error(format!(
                    "{FULL} {} MiB (the limit is in File › Build settings)",
                    most >> 20
                )));
            }
        } else {
            used.fetch_sub(self.bytes - bytes, Ordering::Relaxed);
        }
        self.bytes = bytes;
        Ok(())
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.memory.0.used.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// What a buffer holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Values {
    Bytes(Vec<u8>),
    Ints(Vec<i32>),
    Floats(Vec<f32>),
}

/// The kinds of buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Bytes,
    Ints,
    Floats,
}

/// The same operation on whichever list it is.
macro_rules! each {
    ($values:expr, $list:ident => $body:expr) => {
        match $values {
            Values::Bytes($list) => $body,
            Values::Ints($list) => $body,
            Values::Floats($list) => $body,
        }
    };
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Bytes => "bytes",
            Self::Ints => "ints",
            Self::Floats => "floats",
        }
    }

    /// Bytes of one value.
    pub fn size(self) -> usize {
        match self {
            Self::Bytes => 1,
            _ => 4,
        }
    }

    fn zeros(self, count: usize) -> Values {
        match self {
            Self::Bytes => Values::Bytes(vec![0; count]),
            Self::Ints => Values::Ints(vec![0; count]),
            Self::Floats => Values::Floats(vec![0.0; count]),
        }
    }
}

impl Values {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Bytes(_) => Kind::Bytes,
            Self::Ints(_) => Kind::Ints,
            Self::Floats(_) => Kind::Floats,
        }
    }

    pub fn len(&self) -> usize {
        each!(self, list => list.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn part(&self, range: std::ops::Range<usize>) -> Self {
        match self {
            Self::Bytes(list) => Self::Bytes(list[range].to_vec()),
            Self::Ints(list) => Self::Ints(list[range].to_vec()),
            Self::Floats(list) => Self::Floats(list[range].to_vec()),
        }
    }
}

#[derive(Debug)]
struct Inner {
    values: RwLock<Values>,
    room: std::sync::Mutex<Room>,
}

/// A shared list of numbers of one kind.
#[derive(Clone, Debug)]
pub struct Buffer(Arc<Inner>);

fn too_long(count: usize) -> Result<()> {
    if count > MAX_VALUES {
        return Err(Error(format!(
            "a list holds at most {MAX_VALUES} values, not {count}"
        )));
    }
    Ok(())
}

impl Buffer {
    pub fn new(memory: &Memory, values: Values) -> Result<Self> {
        too_long(values.len())?;
        let room = memory.take(values.len() * values.kind().size())?;
        Ok(Self(Arc::new(Inner {
            values: RwLock::new(values),
            room: std::sync::Mutex::new(room),
        })))
    }

    pub fn zeros(memory: &Memory, kind: Kind, count: usize) -> Result<Self> {
        too_long(count)?;
        // Counted before it is allocated.
        let room = memory.take(count * kind.size())?;
        Ok(Self(Arc::new(Inner {
            values: RwLock::new(kind.zeros(count)),
            room: std::sync::Mutex::new(room),
        })))
    }

    pub fn read(&self) -> RwLockReadGuard<'_, Values> {
        self.0.values.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Values> {
        self.0
            .values
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn kind(&self) -> Kind {
        self.read().kind()
    }

    pub fn len(&self) -> usize {
        self.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether two handles are of one list.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Change the values where they are; the length must stay.
    pub fn change<R>(&self, change: impl FnOnce(&mut Values) -> R) -> R {
        let mut values = self.write();
        let (kind, count) = (values.kind(), values.len());
        let result = change(&mut values);
        debug_assert!(values.kind() == kind && values.len() == count);
        result
    }

    /// Make it longer (with zeros) or shorter.
    pub fn resize(&self, count: usize) -> Result<()> {
        too_long(count)?;
        let mut values = self.write();
        let size = values.kind().size();
        let mut room = self.0.room.lock().unwrap_or_else(PoisonError::into_inner);
        room.resize(count * size)?;
        each!(&mut *values, list => {
            list.resize(count, Default::default());
            // Memory of a list that became much shorter goes back.
            if list.capacity() > count.max(64) * 4 {
                list.shrink_to_fit();
            }
        });
        Ok(())
    }

    /// Take other values, of any length but the same kind.
    pub fn replace(&self, next: Values) -> Result<()> {
        too_long(next.len())?;
        let mut values = self.write();
        if values.kind() != next.kind() {
            return Err(Error(format!(
                "{} cannot take {}",
                values.kind().name(),
                next.kind().name()
            )));
        }
        let mut room = self.0.room.lock().unwrap_or_else(PoisonError::into_inner);
        room.resize(next.len() * next.kind().size())?;
        *values = next;
        Ok(())
    }

    /// The range `from .. from + count`, if it is inside.
    fn range(&self, from: i64, count: i64) -> Result<std::ops::Range<usize>> {
        let len = self.len();
        let range = usize::try_from(from)
            .ok()
            .zip(usize::try_from(count).ok())
            .and_then(|(from, count)| Some(from..from.checked_add(count)?))
            .filter(|range| range.end <= len);
        range.ok_or_else(|| {
            Error(format!(
                "{count} values from {from} are not inside a list of {len}"
            ))
        })
    }

    /// A copy of a part.
    pub fn slice(&self, memory: &Memory, from: i64, count: i64) -> Result<Self> {
        let range = self.range(from, count)?;
        let part = self.read().part(range);
        Self::new(memory, part)
    }

    /// Copy all of `other` over the values from `at` on.
    pub fn write_at(&self, at: i64, other: &Self) -> Result<()> {
        let range = self.range(at, other.len() as i64)?;
        if self.same(other) {
            return Ok(());
        }
        let from = other.read();
        let mut into = self.write();
        match (&mut *into, &*from) {
            (Values::Bytes(into), Values::Bytes(from)) => into[range].copy_from_slice(from),
            (Values::Ints(into), Values::Ints(from)) => into[range].copy_from_slice(from),
            (Values::Floats(into), Values::Floats(from)) => into[range].copy_from_slice(from),
            (into, from) => {
                return Err(Error(format!(
                    "{} cannot take {}",
                    into.kind().name(),
                    from.kind().name()
                )))
            }
        }
        Ok(())
    }

    /// Put all of `other` after the values.
    pub fn append(&self, other: &Self) -> Result<()> {
        if self.kind() != other.kind() {
            return Err(Error(format!(
                "{} cannot take {}",
                self.kind().name(),
                other.kind().name()
            )));
        }
        let added = other.read().clone();
        let at = self.len();
        self.resize(at + added.len())?;
        self.change(|values| match (values, added) {
            (Values::Bytes(into), Values::Bytes(from)) => into[at..].copy_from_slice(&from),
            (Values::Ints(into), Values::Ints(from)) => into[at..].copy_from_slice(&from),
            (Values::Floats(into), Values::Floats(from)) => into[at..].copy_from_slice(&from),
            _ => {}
        });
        Ok(())
    }

    /// The numbers of a list of floats.
    pub fn floats(&self) -> Option<Reading<'_, f32>> {
        Reading::new(self.read(), |values| match values {
            Values::Floats(list) => Some(list),
            _ => None,
        })
    }

    pub fn ints(&self) -> Option<Reading<'_, i32>> {
        Reading::new(self.read(), |values| match values {
            Values::Ints(list) => Some(list),
            _ => None,
        })
    }

    pub fn bytes(&self) -> Option<Reading<'_, u8>> {
        Reading::new(self.read(), |values| match values {
            Values::Bytes(list) => Some(list),
            _ => None,
        })
    }
}

/// The values of a buffer while they are looked at.
pub struct Reading<'a, T> {
    values: RwLockReadGuard<'a, Values>,
    of: fn(&Values) -> Option<&Vec<T>>,
}

impl<'a, T> Reading<'a, T> {
    fn new(
        values: RwLockReadGuard<'a, Values>,
        of: fn(&Values) -> Option<&Vec<T>>,
    ) -> Option<Self> {
        of(&values)?;
        Some(Self { values, of })
    }
}

impl<T> Deref for Reading<'_, T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        (self.of)(&self.values).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_are_shared_copied_and_counted() {
        let memory = Memory::default();
        let list = Buffer::zeros(&memory, Kind::Floats, 100).unwrap();
        assert_eq!(memory.used(), 400);
        let same = list.clone();
        same.change(|values| {
            let Values::Floats(list) = values else {
                panic!()
            };
            list[7] = 2.5;
        });
        assert_eq!(list.floats().unwrap()[7], 2.5);
        assert!(list.ints().is_none());
        let part = list.slice(&memory, 5, 10).unwrap();
        assert_eq!((part.len(), part.floats().unwrap()[2]), (10, 2.5));
        assert_eq!(memory.used(), 440);
        list.write_at(90, &part).unwrap();
        assert_eq!(list.floats().unwrap()[92], 2.5);
        part.append(&list).unwrap();
        assert_eq!(part.len(), 110);
        list.append(&list.clone()).unwrap();
        assert_eq!(list.len(), 200);
        list.resize(3).unwrap();
        assert_eq!(memory.used(), 12 + 440);
        drop((list, same));
        assert_eq!(memory.used(), 440);
        drop(part);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn wrong_places_kinds_and_sizes_are_refused() {
        let memory = Memory::default();
        let ints = Buffer::zeros(&memory, Kind::Ints, 4).unwrap();
        let bytes = Buffer::zeros(&memory, Kind::Bytes, 2).unwrap();
        let told = |result: Result<()>| result.unwrap_err().0;
        assert!(told(ints.write_at(0, &bytes)).contains("ints cannot take bytes"));
        assert!(told(ints.append(&bytes)).contains("ints cannot take bytes"));
        for (from, count) in [(-1, 2), (3, 2), (0, -1), (i64::MAX, 1)] {
            let error = ints.slice(&memory, from, count).unwrap_err();
            assert!(error.0.contains("not inside a list of 4"), "{error}");
        }
        assert!(ints.resize(MAX_VALUES + 1).is_err());
        assert_eq!(ints.len(), 4);
        // Together they have a limit; a refused one takes nothing.
        let big: Vec<_> = (0..8)
            .map(|_| Buffer::zeros(&memory, Kind::Floats, MAX_VALUES).map_err(|error| error.0))
            .collect();
        assert!(big[6].is_ok());
        assert!(big[7].as_ref().unwrap_err().contains("512 MiB"));
        drop(big);
        assert_eq!(memory.used(), 18);
    }
}
