//! Values scripts save (`ctx.save`) and their files. Small values are one
//! JSON file; every list of bytes, ints or floats is a binary file of its
//! own, so that a big one costs no text and the others are not written
//! again for it. The JSON file names the files of the lists: a change
//! writes new ones beside the old and then replaces the JSON file, so that
//! what was saved together is found together after a crash. A thread
//! writes; lists are read when a script loads them.
use crate::buffers::Values;
use axiom_core::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

/// Most bytes of the lists a game keeps.
pub const MAX_LIST_BYTES: usize = 512 * 1024 * 1024;

/// A saved value.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    Json(Arc<serde_json::Value>),
    /// Just saved; only until it is on the disk.
    List(Arc<Values>),
    /// On the disk.
    Stored(Arc<Stored>),
}

/// A list that is in its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    path: PathBuf,
    key: String,
    /// Bytes of its numbers.
    bytes: usize,
}

impl Stored {
    /// Read the numbers, whole or not at all.
    pub fn read(&self) -> Result<Values> {
        let bytes = std::fs::read(&self.path)
            .map_err(|error| Error(format!("the saved list {} is lost: {error}", self.key)))?;
        match decode(&bytes) {
            Some((key, values)) if key == self.key => Ok(values),
            _ => Err(Error(format!(
                "the saved list {} is damaged ({})",
                self.key,
                self.path.display()
            ))),
        }
    }
}

/// A list that has got to the disk: its name, what was saved, where it is.
pub type Written = (String, Arc<Values>, Arc<Stored>);

/// A value by its name; none: it was deleted.
pub type Change = (String, Option<Saved>);

/// The values of a running game.
#[derive(Clone, Default)]
pub(crate) struct Saves {
    pub values: BTreeMap<String, Saved>,
    changed: BTreeSet<String>,
}

fn list_bytes(values: &Values) -> usize {
    values.len() * values.kind().size()
}

impl Saves {
    pub fn set(&mut self, key: &str, value: Saved) -> Result<()> {
        if self.values.get(key) == Some(&value) {
            return Ok(());
        }
        if let Saved::List(new) = &value {
            let others = self.values.iter().filter(|(name, _)| *name != key);
            let held: usize = others
                .map(|(_, value)| match value {
                    Saved::List(list) => list_bytes(list),
                    Saved::Stored(stored) => stored.bytes,
                    Saved::Json(_) => 0,
                })
                .sum();
            if held + list_bytes(new) > MAX_LIST_BYTES {
                return Err(Error(format!(
                    "save {key}: saved lists take at most {} MiB together",
                    MAX_LIST_BYTES >> 20
                )));
            }
        }
        self.values.insert(key.to_owned(), value);
        self.changed.insert(key.to_owned());
        Ok(())
    }

    pub fn remove(&mut self, key: &str) {
        if self.values.remove(key).is_some() {
            self.changed.insert(key.to_owned());
        }
    }

    pub fn clear(&mut self) {
        self.changed
            .extend(std::mem::take(&mut self.values).into_keys());
    }

    /// Lists that are on the disk now need no room here.
    pub fn settle(&mut self, written: Vec<Written>) {
        for (key, list, stored) in written {
            // Another one may have been saved meanwhile.
            let now = self.values.get(&key);
            if matches!(now, Some(Saved::List(now)) if Arc::ptr_eq(now, &list)) {
                self.values.insert(key, Saved::Stored(stored));
            }
        }
    }

    pub fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// What changed since the last call.
    pub fn take_changes(&mut self) -> Vec<Change> {
        let changed = std::mem::take(&mut self.changed).into_iter();
        changed
            .map(|key| {
                let value = self.values.get(&key).cloned();
                (key, value)
            })
            .collect()
    }
}

const MAGIC: &[u8; 8] = b"AXSAVE1\n";

fn hash(bytes: &[u8], start: u64) -> u64 {
    // Eight bytes at once: lists are long.
    let (words, rest) = bytes.as_chunks::<8>();
    let mix = |hash: u64, word: u64| (hash ^ word).wrapping_mul(0x0100_0000_01b3).rotate_left(23);
    let hash = words
        .iter()
        .fold(start, |hash, word| mix(hash, u64::from_le_bytes(*word)));
    rest.iter()
        .fold(hash, |hash, byte| mix(hash, u64::from(*byte)))
}

/// The folder of the lists beside the file of the other values.
fn folder(file: &Path) -> PathBuf {
    file.with_extension("lists")
}

/// The names of a list's files begin with this.
fn list_name(key: &str) -> String {
    let [a, b] = [0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15].map(|at| hash(key.as_bytes(), at));
    format!("{a:016x}{b:016x}")
}

/// A JSON value that names the file of a list.
const LIST: &str = "$list";

fn named(value: &serde_json::Value) -> Option<(&str, usize)> {
    let [name, bytes] = value.as_object()?.get(LIST)?.as_array()?.as_slice() else {
        return None;
    };
    let name = name.as_str()?;
    // Only files of the folder itself.
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    plain.then_some((name, usize::try_from(bytes.as_u64()?).ok()?))
}

/// The kind, the name, the numbers and a sum over all of them.
fn encode(key: &str, values: &Values) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(list_bytes(values) + key.len() + 40);
    bytes.extend(MAGIC);
    bytes.extend((values.kind() as u32).to_le_bytes());
    bytes.extend((key.len() as u32).to_le_bytes());
    bytes.extend((values.len() as u64).to_le_bytes());
    bytes.extend(key.as_bytes());
    match values {
        Values::Bytes(list) => bytes.extend(list),
        Values::Ints(list) => bytes.extend(list.iter().flat_map(|value| value.to_le_bytes())),
        Values::Floats(list) => bytes.extend(list.iter().flat_map(|value| value.to_le_bytes())),
    }
    let sum = hash(&bytes, 0);
    bytes.extend(sum.to_le_bytes());
    bytes
}

fn decode(bytes: &[u8]) -> Option<(String, Values)> {
    let (bytes, sum) = bytes.split_last_chunk::<8>()?;
    if hash(bytes, 0) != u64::from_le_bytes(*sum) {
        return None;
    }
    let (magic, bytes) = bytes.split_first_chunk::<8>()?;
    let (kind, bytes) = bytes.split_first_chunk::<4>()?;
    let (name, bytes) = bytes.split_first_chunk::<4>()?;
    let (count, bytes) = bytes.split_first_chunk::<8>()?;
    let (name, bytes) = bytes.split_at_checked(u32::from_le_bytes(*name) as usize)?;
    let name = std::str::from_utf8(name).ok()?.to_owned();
    let words = bytes.as_chunks::<4>().0.iter();
    let values = match u32::from_le_bytes(*kind) {
        0 => Values::Bytes(bytes.to_vec()),
        1 => Values::Ints(words.map(|word| i32::from_le_bytes(*word)).collect()),
        2 => Values::Floats(words.map(|word| f32::from_le_bytes(*word)).collect()),
        _ => return None,
    };
    let whole = magic == MAGIC
        && u64::from_le_bytes(*count) == values.len() as u64
        && list_bytes(&values) == bytes.len();
    whole.then_some((name, values))
}

/// Write a file so that a crash, of the computer too, leaves the old one or
/// the new one.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = path.with_extension("tmp");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

/// What the JSON file holds.
type Texts = BTreeMap<String, serde_json::Value>;

/// The files of lists it names.
fn names(texts: &Texts) -> BTreeSet<&str> {
    let named = texts.values().filter_map(named);
    named.map(|(name, _)| name).collect()
}

/// The JSON file as it was before the last change.
fn previous(file: &Path) -> PathBuf {
    file.with_extension("previous.json")
}

/// Keep the JSON file while another takes its place. A second name costs
/// nothing; where there are none it is copied. Best effort: without it the
/// new one is written all the same.
fn keep_previous(file: &Path) {
    if !file.exists() {
        return;
    }
    let (kept, new) = (previous(file), file.with_extension("previous.tmp"));
    let _ = std::fs::remove_file(&new);
    let made = std::fs::hard_link(file, &new).or_else(|_| std::fs::copy(file, &new).map(drop));
    if made.is_ok() {
        let _ = std::fs::rename(&new, &kept);
    }
    // A second name of the same file is not replaced by a rename on Unix.
    let _ = std::fs::remove_file(&new);
}

/// A file of a list, not read yet.
struct Found {
    name: String,
    number: u64,
    /// From before the files were numbered.
    old: bool,
}

impl Found {
    /// The list's own name and how the JSON file tells of it, when the file
    /// is whole.
    fn read(&self, file: &Path) -> Option<(String, serde_json::Value)> {
        let bytes = std::fs::read(folder(file).join(&self.name)).ok()?;
        let (key, values) = decode(&bytes)?;
        let value = serde_json::json!({ LIST: [self.name, list_bytes(&values)] });
        Some((key, value))
    }
}

fn found_lists(file: &Path) -> Vec<Found> {
    let entries = std::fs::read_dir(folder(file)).into_iter().flatten();
    let names = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned());
    names
        .filter_map(|name| {
            let stem = name.strip_suffix(".bin")?;
            let (number, old) = match stem.split_once('-') {
                Some((_, number)) => (number.parse().ok()?, false),
                None => (0, true),
            };
            Some(Found { name, number, old })
        })
        .collect()
}

/// What was saved when the JSON file is lost: the values of the one before
/// it, and the newest whole file of each list. The lists tell their names
/// themselves.
fn recover(file: &Path, before: Option<Texts>, found: &[Found], errors: &mut Vec<String>) -> Texts {
    let mut texts = before.unwrap_or_default();
    texts.retain(|_, value| named(value).is_none());
    let values = texts.len();
    let mut newest: Vec<&Found> = found.iter().collect();
    newest.sort_by_key(|list| std::cmp::Reverse(list.number));
    let mut lists = Texts::new();
    // Names begin with a sum of the list's name: older ones are not read.
    let mut done = BTreeSet::new();
    for list in newest {
        let which = list.name.get(..32).unwrap_or(&list.name);
        if done.contains(which) {
            continue;
        }
        if let Some((key, value)) = list.read(file) {
            done.insert(which);
            lists.insert(key, value);
        }
    }
    errors.push(format!(
        "found again: {} saved lists and {values} values of the time before",
        lists.len()
    ));
    texts.extend(lists);
    // From now on it is named again.
    let written = serde_json::to_vec_pretty(&texts).map_err(std::io::Error::from);
    if let Err(error) = written.and_then(|bytes| write(file, &bytes)) {
        errors.push(format!("the values could not be saved: {error}"));
    }
    texts
}

enum Order {
    Write(Vec<Change>),
    /// Answer when everything before is on the disk.
    Tell(Sender<()>),
}

/// The files of a game's saved values and the thread that writes them.
/// Dropping it waits until all is written.
pub struct SaveFiles {
    orders: Option<Sender<Order>>,
    thread: Option<std::thread::JoinHandle<()>>,
    errors: Arc<Mutex<Vec<String>>>,
    written: Arc<Mutex<Vec<Written>>>,
}

impl SaveFiles {
    /// Read what is there. What cannot be read is told and put aside, not
    /// written over. Without the JSON file the one before it and the lists
    /// themselves say what was saved, and no file is removed.
    pub fn open(file: PathBuf) -> (Self, BTreeMap<String, Saved>) {
        let mut errors = Vec::new();
        let found = found_lists(&file);
        let next = found.iter().map(|list| list.number + 1).max().unwrap_or(0);
        let before = std::fs::read(previous(&file)).ok();
        let before = before.and_then(|bytes| serde_json::from_slice::<Texts>(&bytes).ok());
        let mut whole = false;
        let mut texts = match std::fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice::<Texts>(&bytes) {
                Ok(values) => {
                    whole = true;
                    values
                }
                Err(error) => {
                    let aside = file.with_extension("broken.json");
                    let _ = std::fs::rename(&file, &aside);
                    errors.push(format!(
                        "the saved values cannot be read ({error}); they are kept as {}",
                        aside.display()
                    ));
                    recover(&file, before.clone(), &found, &mut errors)
                }
            },
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    errors.push(format!("the saved values cannot be read: {error}"));
                }
                if before.is_some() || !found.is_empty() {
                    recover(&file, before.clone(), &found, &mut errors)
                } else {
                    Texts::new()
                }
            }
        };
        if whole {
            // Lists from before the JSON file named them.
            for list in found.iter().filter(|list| list.old) {
                if !names(&texts).contains(list.name.as_str()) {
                    if let Some((key, value)) = list.read(&file) {
                        texts.entry(key).or_insert(value);
                    }
                }
            }
        }
        let mut values: BTreeMap<String, Saved> = BTreeMap::new();
        for (key, value) in &texts {
            let saved = match named(value) {
                Some((name, bytes)) => {
                    if !found.iter().any(|list| list.name == name) {
                        errors.push(format!("the saved list {key} is lost"));
                        continue;
                    }
                    Saved::Stored(Arc::new(Stored {
                        path: folder(&file).join(name),
                        key: key.clone(),
                        bytes,
                    }))
                }
                None => Saved::Json(Arc::new(value.clone())),
            };
            values.insert(key.clone(), saved);
        }
        // What a crash left behind, or nobody names any more: only when it is
        // known what is named.
        if whole {
            let mut used = names(&texts);
            used.extend(before.iter().flat_map(names));
            for entry in std::fs::read_dir(folder(&file))
                .into_iter()
                .flatten()
                .flatten()
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                let ours = name.ends_with(".tmp") || name.contains('-');
                if ours && !used.contains(name.as_str()) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let errors = Arc::new(Mutex::new(errors));
        let (orders, waiting) = std::sync::mpsc::channel();
        let told = errors.clone();
        let written = Arc::new(Mutex::new(Vec::new()));
        let done = written.clone();
        let thread = std::thread::Builder::new()
            .name("axiom-saves".into())
            .spawn(move || {
                let mut writer = Writer {
                    file,
                    texts,
                    before: before.unwrap_or_default(),
                    next,
                    pending: BTreeMap::new(),
                };
                writer.work(&waiting, &told, &done);
            });
        let files = Self {
            orders: Some(orders),
            thread: thread.ok(),
            errors,
            written,
        };
        (files, values)
    }

    /// Write changes, soon and off this thread.
    pub fn store(&self, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        let orders = self.orders.as_ref();
        if orders.is_none_or(|orders| orders.send(Order::Write(changes)).is_err()) {
            let text = "the values are not saved: the thread that writes is gone";
            hold(&self.errors).push(text.into());
        }
    }

    /// Wait until everything given so far is on the disk.
    pub fn flush(&self) {
        let (tell, told) = std::sync::mpsc::channel();
        if let Some(orders) = &self.orders {
            if orders.send(Order::Tell(tell)).is_ok() {
                let _ = told.recv();
            }
        }
    }

    /// Lists that got to the disk since the last call.
    pub fn take_written(&self) -> Vec<Written> {
        std::mem::take(&mut hold(&self.written))
    }

    /// What went wrong since the last call.
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut hold(&self.errors))
    }
}

impl Drop for SaveFiles {
    fn drop(&mut self) {
        self.orders = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        for error in self.take_errors() {
            eprintln!("{error}");
        }
    }
}

fn hold<T>(list: &Mutex<Vec<T>>) -> std::sync::MutexGuard<'_, Vec<T>> {
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Writer {
    file: PathBuf,
    /// The JSON file as it is on the disk.
    texts: Texts,
    /// The one before it: its lists are kept as well.
    before: Texts,
    /// The number of the next file of a list.
    next: u64,
    /// Changes that are not on the disk yet.
    pending: BTreeMap<String, Option<Saved>>,
}

impl Writer {
    fn work(
        &mut self,
        waiting: &Receiver<Order>,
        errors: &Mutex<Vec<String>>,
        done: &Mutex<Vec<Written>>,
    ) {
        while let Ok(first) = waiting.recv() {
            // Of a value that changes all the time only the last is written.
            let mut tell = Vec::new();
            for order in std::iter::once(first).chain(waiting.try_iter()) {
                match order {
                    Order::Write(list) => self.pending.extend(list),
                    Order::Tell(whom) => tell.push(whom),
                }
            }
            if !self.pending.is_empty() {
                match self.commit() {
                    Ok(written) => hold(done).extend(written),
                    // The changes stay and are tried again with the next.
                    Err(error) => hold(errors).push(error),
                }
            }
            for whom in tell {
                let _ = whom.send(());
            }
        }
    }

    /// Put all pending changes on the disk, or none of them.
    fn commit(&mut self) -> std::result::Result<Vec<Written>, String> {
        let mut texts = self.texts.clone();
        let (mut written, mut made) = (Vec::new(), Vec::new());
        let mut result = Ok(());
        for (key, value) in &self.pending {
            match value {
                None => drop(texts.remove(key)),
                Some(Saved::Json(value)) => {
                    texts.insert(key.clone(), (**value).clone());
                }
                // It is there already.
                Some(Saved::Stored(_)) => {}
                Some(Saved::List(values)) => {
                    let name = format!("{}-{}.bin", list_name(key), self.next);
                    self.next += 1;
                    let path = folder(&self.file).join(&name);
                    if let Err(error) = write(&path, &encode(key, values)) {
                        result = Err(format!("{key} could not be saved: {error}"));
                        break;
                    }
                    made.push(path.clone());
                    let bytes = list_bytes(values);
                    texts.insert(key.clone(), serde_json::json!({ LIST: [name, bytes] }));
                    let stored = Stored {
                        path,
                        key: key.clone(),
                        bytes,
                    };
                    written.push((key.clone(), values.clone(), Arc::new(stored)));
                }
            }
        }
        // From here on the new ones count.
        let result = result.and_then(|()| {
            serde_json::to_vec_pretty(&texts)
                .map_err(std::io::Error::from)
                .and_then(|bytes| {
                    keep_previous(&self.file);
                    write(&self.file, &bytes)
                })
                .map_err(|error| format!("the values could not be saved: {error}"))
        });
        if let Err(error) = result {
            for path in made {
                let _ = std::fs::remove_file(path);
            }
            return Err(error);
        }
        // After the first time there is none before it: a copy, which what
        // happens to the file itself does not touch.
        let kept = previous(&self.file);
        if !kept.exists() {
            let _ = std::fs::copy(&self.file, kept);
        }
        let used: BTreeSet<&str> = names(&texts).union(&names(&self.texts)).copied().collect();
        for name in names(&self.before).difference(&used) {
            let _ = std::fs::remove_file(folder(&self.file).join(name));
        }
        self.before = std::mem::replace(&mut self.texts, texts);
        self.pending.clear();
        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn place(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("axiom-saves-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder.join("saves.json")
    }

    fn json(value: serde_json::Value) -> Option<Saved> {
        Some(Saved::Json(Arc::new(value)))
    }

    fn list(values: Values) -> Option<Saved> {
        Some(Saved::List(Arc::new(values)))
    }

    /// What a list says when it is read.
    fn read(values: &BTreeMap<String, Saved>, key: &str) -> Option<Values> {
        match values.get(key)? {
            Saved::Stored(stored) => stored.read().ok(),
            other => panic!("{other:?} is in memory"),
        }
    }

    fn files(file: &Path) -> Vec<String> {
        let found = std::fs::read_dir(folder(file)).unwrap().flatten();
        found
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn values_and_lists_come_back_changed_and_deleted_ones_too() {
        let file = place("back");
        let (files, values) = SaveFiles::open(file.clone());
        assert!(values.is_empty());
        let floats = Values::Floats((0..200_000).map(|at| at as f32 * 0.5).collect());
        files.store(vec![
            ("score".into(), json(json!(7))),
            ("map".into(), list(floats.clone())),
            ("ids".into(), list(Values::Ints(vec![-1, 2]))),
            ("raw".into(), list(Values::Bytes(vec![1, 2, 3]))),
        ]);
        // A list in the place of a number and the other way round.
        files.store(vec![
            ("score".into(), list(Values::Bytes(vec![9]))),
            ("ids".into(), json(json!("none"))),
            ("raw".into(), None),
        ]);
        drop(files);
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(values.len(), 3);
        assert_eq!(read(&values, "score"), Some(Values::Bytes(vec![9])));
        assert_eq!(values.get("ids").cloned(), json(json!("none")));
        assert_eq!(read(&values, "map"), Some(floats));
        drop(files);
        // Those of the time before are kept once, and no longer.
        for number in 0..3 {
            let (files, _) = SaveFiles::open(file.clone());
            files.store(vec![("n".into(), json(json!(number)))]);
        }
        assert_eq!(self::files(&file).len(), 2, "old ones are gone");
        let (files, _) = SaveFiles::open(file.clone());
        assert!(files.take_errors().is_empty());
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_file_is_told_and_harms_no_other() {
        let file = place("damaged");
        let (files, _) = SaveFiles::open(file.clone());
        files.store(vec![
            ("a".into(), list(Values::Ints(vec![1, 2, 3]))),
            ("b".into(), list(Values::Ints(vec![4]))),
            ("c".into(), json(json!(1))),
        ]);
        drop(files);
        let (files, values) = SaveFiles::open(file.clone());
        let Some(Saved::Stored(a)) = values.get("a") else {
            panic!("not stored");
        };
        let mut bytes = std::fs::read(&a.path).unwrap();
        bytes[30] ^= 1;
        std::fs::write(&a.path, &bytes).unwrap();
        assert!(a.read().unwrap_err().0.contains("damaged"));
        assert_eq!(read(&values, "b"), Some(Values::Ints(vec![4])));
        std::fs::remove_file(&a.path).unwrap();
        assert!(a.read().unwrap_err().0.contains("lost"));
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut]).is_none());
        }
        drop(files);
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(values.keys().collect::<Vec<_>>(), ["b", "c"]);
        assert!(files.take_errors()[0].contains("a is lost"));
        drop(files);
        std::fs::write(&file, "{\"c\": ").unwrap();
        let (files, _) = SaveFiles::open(file.clone());
        let told = files.take_errors();
        assert!(told[0].contains("broken.json"), "{told:?}");
        assert!(file.with_extension("broken.json").exists());
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// Lists saved in one tick are found together, wherever a crash comes.
    #[test]
    fn what_was_saved_together_is_found_together() {
        let file = place("together");
        let both = |number: i32| {
            vec![
                ("a".into(), list(Values::Ints(vec![number; 3]))),
                ("b".into(), list(Values::Ints(vec![number; 5]))),
                ("n".into(), json(json!(number))),
            ]
        };
        let (files, _) = SaveFiles::open(file.clone());
        files.store(both(1));
        files.flush();
        let old = std::fs::read(&file).unwrap();
        let first: Vec<_> = self::files(&file)
            .into_iter()
            .map(|name| {
                (
                    name.clone(),
                    std::fs::read(folder(&file).join(&name)).unwrap(),
                )
            })
            .collect();
        files.store(both(2));
        drop(files);
        // The new lists are there and the JSON file is still the old one.
        std::fs::remove_file(previous(&file)).unwrap();
        std::fs::write(&file, old).unwrap();
        for (name, bytes) in first {
            std::fs::write(folder(&file).join(name), bytes).unwrap();
        }
        std::fs::write(folder(&file).join("half.tmp"), "x").unwrap();
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(read(&values, "a"), Some(Values::Ints(vec![1; 3])));
        assert_eq!(read(&values, "b"), Some(Values::Ints(vec![1; 5])));
        assert_eq!(values.get("n").cloned(), json(json!(1)));
        assert_eq!(self::files(&file).len(), 2, "the rest is swept up");
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// The JSON file is cut off: the lists are all there, and the numbers as
    /// they were one change ago.
    #[test]
    fn without_the_json_file_lists_are_found_by_themselves() {
        let ways: [fn(&Path); 3] = [
            |file| {
                let bytes = std::fs::read(file).unwrap();
                std::fs::write(file, &bytes[..bytes.len() / 2]).unwrap();
            },
            |file| std::fs::write(file, "").unwrap(),
            |file| std::fs::remove_file(file).unwrap(),
        ];
        for (way, spoil) in ways.into_iter().enumerate() {
            let file = place(&format!("cut-{way}"));
            let big = Values::Ints((0..100_000).collect());
            for (number, list_now) in [(1, Values::Ints(vec![1])), (2, big.clone())] {
                let (files, _) = SaveFiles::open(file.clone());
                files.store(vec![
                    ("big".into(), list(list_now)),
                    ("small".into(), list(Values::Bytes(vec![9]))),
                    ("n".into(), json(json!(number))),
                ]);
            }
            let there = self::files(&file).len();
            assert_eq!(there, 4, "the last ones and those before");
            spoil(&file);
            for again in 0..2 {
                let (files, values) = SaveFiles::open(file.clone());
                assert_eq!(read(&values, "big"), Some(big.clone()), "{way} {again}");
                assert_eq!(read(&values, "small"), Some(Values::Bytes(vec![9])));
                assert_eq!(values.get("n").cloned(), json(json!(1)));
                let told = files.take_errors().join(" ");
                assert_eq!(told.contains("2 saved lists"), again == 0, "{told}");
            }
            // Everything goes on as ever, with new numbers.
            let (files, _) = SaveFiles::open(file.clone());
            files.store(vec![("big".into(), list(Values::Ints(vec![3])))]);
            drop(files);
            let (files, values) = SaveFiles::open(file.clone());
            assert_eq!(read(&values, "big"), Some(Values::Ints(vec![3])));
            drop(files);
            std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        }
    }

    /// Saved once, then cut off: nothing is lost.
    #[test]
    fn the_very_first_save_has_a_copy() {
        let file = place("first");
        let (files, _) = SaveFiles::open(file.clone());
        files.store(vec![
            ("big".into(), list(Values::Ints(vec![5; 1000]))),
            ("n".into(), json(json!(7))),
        ]);
        drop(files);
        let open = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        open.set_len(20).unwrap();
        drop(open);
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(read(&values, "big"), Some(Values::Ints(vec![5; 1000])));
        assert_eq!(values.get("n").cloned(), json(json!(7)));
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// The newest file of a list is damaged as well: the one before it is
    /// better than none.
    #[test]
    fn a_damaged_list_gives_way_to_an_older_one() {
        let file = place("older");
        for number in 1..3 {
            let (files, _) = SaveFiles::open(file.clone());
            files.store(vec![("a".into(), list(Values::Ints(vec![number])))]);
        }
        let mut lists = self::files(&file);
        lists.sort();
        std::fs::write(folder(&file).join(lists.last().unwrap()), "x").unwrap();
        std::fs::write(&file, "{").unwrap();
        std::fs::remove_file(previous(&file)).unwrap();
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(read(&values, "a"), Some(Values::Ints(vec![1])));
        assert_eq!(self::files(&file).len(), 2, "nothing is removed");
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// Lists take no memory once they are written, and those of the version
    /// before are found.
    #[test]
    fn lists_are_let_go_when_they_are_written() {
        let file = place("lazy");
        let (files, _) = SaveFiles::open(file.clone());
        let mut saves = Saves::default();
        let big = list(Values::Floats(vec![1.5; 1000])).unwrap();
        saves.set("big", big.clone()).unwrap();
        files.store(saves.take_changes());
        files.flush();
        // Changed meanwhile: the new one is not lost.
        let other = list(Values::Ints(vec![7])).unwrap();
        let written = files.take_written();
        assert_eq!(written.len(), 1);
        let mut later = saves.clone();
        later.set("big", other.clone()).unwrap();
        later.settle(written.clone());
        assert_eq!(later.values.get("big"), Some(&other));
        saves.settle(written);
        assert_eq!(
            read(&saves.values, "big"),
            Some(Values::Floats(vec![1.5; 1000]))
        );
        assert!(!saves.has_changed());
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
        let old = folder(&file).join(format!("{}.bin", list_name("map")));
        write(&old, &encode("map", &Values::Bytes(vec![1, 2]))).unwrap();
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(read(&values, "map"), Some(Values::Bytes(vec![1, 2])));
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_place_that_cannot_be_written_is_told() {
        let file = place("shut");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A file where the folder of the lists should be.
        std::fs::write(folder(&file), "x").unwrap();
        let (files, _) = SaveFiles::open(file.clone());
        files.store(vec![("map".into(), list(Values::Ints(vec![1])))]);
        files.flush();
        let told = files.take_errors();
        assert!(told[0].starts_with("map could not be saved"), "{told:?}");
        // It is tried again with the next change.
        std::fs::remove_file(folder(&file)).unwrap();
        files.store(vec![("n".into(), json(json!(1)))]);
        files.flush();
        assert!(files.take_errors().is_empty());
        assert_eq!(files.take_written().len(), 1);
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
