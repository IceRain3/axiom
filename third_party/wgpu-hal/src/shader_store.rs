//! Added for Axiom: compiled shaders kept on the disk.
//!
//! Direct3D's compiler takes up to seconds for a shader, and wgpu keeps
//! nothing of what it made. What comes out follows from the text, the entry
//! point, the target and the flags alone, not from the graphics card, so that
//! it may be made on one computer and used on another.
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{PoisonError, RwLock};

const MAGIC: &[u8; 8] = b"AXSHDR\x00\x01";
/// Against a broken file, not against a large shader.
const MOST: usize = 64 << 20;

#[derive(Default)]
struct Places {
    read: Vec<PathBuf>,
    write: Option<PathBuf>,
}

static PLACES: RwLock<Places> = RwLock::new(Places {
    read: Vec::new(),
    write: None,
});
static FOUND: AtomicUsize = AtomicUsize::new(0);
static MADE: AtomicUsize = AtomicUsize::new(0);

/// Folders to look for compiled shaders in, and the one to put new ones into
/// (it is looked into as well). Nothing is kept until this is called.
pub fn keep_in(read: Vec<PathBuf>, write: Option<PathBuf>) {
    *PLACES.write().unwrap_or_else(PoisonError::into_inner) = Places { read, write };
}

/// How many shaders were found compiled, and how many had to be compiled,
/// since the program began.
pub fn counts() -> (usize, usize) {
    (FOUND.load(Ordering::Relaxed), MADE.load(Ordering::Relaxed))
}

/// 128 bits of a text, the same on every computer and for every version of
/// the standard library (FNV-1a from two beginnings).
struct Sum(u64);

impl Hasher for Sum {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn sum(seed: u64, parts: &[&[u8]]) -> u64 {
    let mut sum = Sum(0xcbf2_9ce4_8422_2325 ^ seed);
    for part in parts {
        (part.len() as u64).to_le_bytes().hash(&mut sum);
        sum.write(part);
    }
    sum.finish()
}

fn name(parts: &[&[u8]]) -> String {
    format!(
        "{:016x}{:016x}.shader",
        sum(0, parts),
        sum(0x9e37_79b9_7f4a_7c15, parts)
    )
}

fn read(file: &Path) -> Option<Vec<u8>> {
    let size = std::fs::metadata(file).ok()?.len();
    if size > MOST as u64 {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    let (head, code) = bytes.split_at_checked(16)?;
    // One that was cut off or changed is compiled anew.
    let whole = head[..8] == *MAGIC && head[8..] == sum(1, &[code]).to_le_bytes();
    (whole && !code.is_empty()).then(|| code.to_vec())
}

fn write(folder: &Path, name: &str, code: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(folder)?;
    // Two threads or programs may make the same one: none sees half of it.
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = folder.join(format!("{}-{number}.part", std::process::id()));
    let mut bytes = Vec::with_capacity(16 + code.len());
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&sum(1, &[code]).to_le_bytes());
    bytes.extend_from_slice(code);
    let done = std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, folder.join(name)));
    if done.is_err() {
        let _ = std::fs::remove_file(part);
    }
    done
}

/// The compiled shader of these parts (the text and all it is compiled with):
/// one that is kept, or what `make` makes.
pub fn of<E>(
    parts: &[&[u8]],
    make: impl FnOnce() -> Result<Vec<u8>, E>,
) -> Result<Vec<u8>, E> {
    let places = PLACES.read().unwrap_or_else(PoisonError::into_inner);
    let kept = places.write.is_some() || !places.read.is_empty();
    let name = kept.then(|| name(parts));
    if let Some(name) = &name {
        let folders = places.read.iter().chain(&places.write);
        if let Some(code) = folders.filter_map(|folder| read(&folder.join(name))).next() {
            FOUND.fetch_add(1, Ordering::Relaxed);
            return Ok(code);
        }
    }
    let folder = places.write.clone();
    drop(places);
    let code = make()?;
    MADE.fetch_add(1, Ordering::Relaxed);
    if let Some((folder, name)) = folder.zip(name) {
        // Without it the next start compiles it again.
        if let Err(error) = write(&folder, &name, &code) {
            log::warn!("a compiled shader is not kept in {}: {error}", folder.display());
        }
    }
    Ok(code)
}
