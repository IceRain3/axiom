//! Values scripts save (`ctx.save`) and their files. Small values are one
//! JSON file; every list of bytes, ints or floats is a binary file of its
//! own, so that a big one costs no text and the others are not written
//! again for it. A thread writes; a crash leaves the old file or the new.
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
    List(Arc<Values>),
}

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

fn list_file(file: &Path, key: &str) -> PathBuf {
    let [a, b] = [0xcbf2_9ce4_8422_2325, 0x9e37_79b9_7f4a_7c15].map(|at| hash(key.as_bytes(), at));
    folder(file).join(format!("{a:016x}{b:016x}.bin"))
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
}

impl SaveFiles {
    /// Read what is there. What cannot be read is told and put aside, not
    /// written over.
    pub fn open(file: PathBuf) -> (Self, BTreeMap<String, Saved>) {
        let mut errors = Vec::new();
        let mut texts = BTreeMap::new();
        if let Ok(bytes) = std::fs::read(&file) {
            match serde_json::from_slice::<BTreeMap<String, serde_json::Value>>(&bytes) {
                Ok(values) => texts = values,
                Err(error) => {
                    let aside = file.with_extension("broken.json");
                    let _ = std::fs::rename(&file, &aside);
                    errors.push(format!(
                        "the saved values cannot be read ({error}); they are kept as {}",
                        aside.display()
                    ));
                }
            }
        }
        let mut values: BTreeMap<String, Saved> = texts
            .iter()
            .map(|(key, value)| (key.clone(), Saved::Json(Arc::new(value.clone()))))
            .collect();
        let lists = std::fs::read_dir(folder(&file)).into_iter().flatten();
        for path in lists.flatten().map(|entry| entry.path()) {
            if path.extension().is_none_or(|kind| kind != "bin") {
                continue;
            }
            match std::fs::read(&path).ok().and_then(|bytes| decode(&bytes)) {
                Some((key, list)) if list_file(&file, &key) == path => {
                    values.insert(key, Saved::List(Arc::new(list)));
                }
                _ => {
                    let _ = std::fs::rename(&path, path.with_extension("broken"));
                    errors.push(format!("the saved list {} is damaged", path.display()));
                }
            }
        }
        let errors = Arc::new(Mutex::new(errors));
        let (orders, waiting) = std::sync::mpsc::channel();
        let told = errors.clone();
        let thread = std::thread::Builder::new()
            .name("axiom-saves".into())
            .spawn(move || work(&file, texts, &waiting, &told));
        let files = Self {
            orders: Some(orders),
            thread: thread.ok(),
            errors,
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

fn hold(errors: &Mutex<Vec<String>>) -> std::sync::MutexGuard<'_, Vec<String>> {
    errors.lock().unwrap_or_else(PoisonError::into_inner)
}

fn work(
    file: &Path,
    mut texts: BTreeMap<String, serde_json::Value>,
    waiting: &Receiver<Order>,
    errors: &Mutex<Vec<String>>,
) {
    while let Ok(first) = waiting.recv() {
        // Of a value that changes all the time only the last is written.
        let (mut changes, mut tell) = (BTreeMap::new(), Vec::new());
        for order in std::iter::once(first).chain(waiting.try_iter()) {
            match order {
                Order::Write(list) => changes.extend(list),
                Order::Tell(whom) => tell.push(whom),
            }
        }
        let told = |what: &str, result: std::io::Result<()>| {
            if let Err(error) = result {
                hold(errors).push(format!("{what} could not be saved: {error}"));
            }
        };
        // The new files come first, then the old ones go: a crash between
        // leaves the one or the other of a value.
        let (mut text, mut old) = (false, Vec::new());
        for (key, value) in changes {
            let list = list_file(file, &key);
            text |= match value {
                Some(Saved::Json(value)) => {
                    old.push(list);
                    texts.insert(key, Arc::unwrap_or_clone(value));
                    true
                }
                Some(Saved::List(values)) => {
                    told(&key, write(&list, &encode(&key, &values)));
                    texts.remove(&key).is_some()
                }
                None => {
                    old.push(list);
                    texts.remove(&key).is_some()
                }
            };
        }
        if text {
            let bytes = serde_json::to_vec_pretty(&texts).map_err(std::io::Error::from);
            told("the values", bytes.and_then(|bytes| write(file, &bytes)));
        }
        for list in old.iter().filter(|list| list.exists()) {
            told("a deleted list", std::fs::remove_file(list));
        }
        for whom in tell {
            let _ = whom.send(());
        }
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
        assert_eq!(values.get("score").cloned(), list(Values::Bytes(vec![9])));
        assert_eq!(values.get("ids").cloned(), json(json!("none")));
        assert_eq!(values.get("map").cloned(), list(floats));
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
        files.flush();
        drop(files);
        // One bit, the end missing, and a write that was cut off.
        let a = list_file(&file, "a");
        let mut bytes = std::fs::read(&a).unwrap();
        bytes[30] ^= 1;
        std::fs::write(&a, &bytes).unwrap();
        std::fs::write(a.with_extension("tmp"), &bytes[..9]).unwrap();
        std::fs::write(&file, "{\"c\": ").unwrap();
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(values.keys().collect::<Vec<_>>(), ["b"]);
        let told = files.take_errors().join(" ");
        assert!(
            told.contains("damaged") && told.contains("broken.json"),
            "{told}"
        );
        assert!(file.with_extension("broken.json").exists());
        files.store(vec![("a".into(), list(Values::Ints(vec![5])))]);
        drop(files);
        let (files, values) = SaveFiles::open(file.clone());
        assert_eq!(values.get("a").cloned(), list(Values::Ints(vec![5])));
        assert!(files.take_errors().is_empty());
        for cut in 0..bytes.len() {
            assert!(decode(&bytes[..cut]).is_none());
        }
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
        drop(files);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}
