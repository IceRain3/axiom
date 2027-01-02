//! Pictures of models and materials: one for each file, whoever asks for
//! it, and its pixels in memory only until the graphics card has them.
use crate::packed::{beside, Meaning, Packed};
use crate::{decode_texture, import, Texture};
use axiom_core::{Error, Result};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::SystemTime;

/// Largest picture file that is read: one of 8192 by 8192 pixels that could
/// not be made smaller at all. Against files that are no pictures.
pub(crate) const MAX_FILE_BYTES: u64 = 256 << 20;

/// When a file was written and its size.
type Stamp = (Option<SystemTime>, u64);

#[derive(Debug)]
pub struct Picture {
    id: u64,
    size: [u32; 2],
    /// Where the pixels can be read again.
    file: Option<PathBuf>,
    pixels: Mutex<Option<Arc<Texture>>>,
}

/// The pictures somebody has, by their files.
type Known = HashMap<PathBuf, (Stamp, Weak<Picture>)>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);
static WHITE: LazyLock<Arc<Picture>> = LazyLock::new(|| Texture::white().into());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The size of a picture that is packed beside its file.
fn packed_size(file: &Path) -> Option<[u32; 2]> {
    let ways = [Meaning::Colors, Meaning::Normals, Meaning::Numbers];
    ways.iter()
        .find_map(|meaning| Packed::size_of(&beside(file, *meaning)).ok())
}

impl Picture {
    fn new(size: [u32; 2], texture: Option<Texture>, file: Option<PathBuf>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            size,
            file,
            pixels: Mutex::new(texture.map(Arc::new)),
        }
    }

    /// The picture of a file; the same one while somebody has it and the
    /// file is as it was.
    pub fn read(file: &Path) -> Result<Arc<Self>> {
        let meta = std::fs::metadata(file).map_err(import::io_error)?;
        let stamp = (meta.modified().ok(), meta.len());
        let known = || {
            let known = lock(&KNOWN);
            let (then, picture) = known.get(file)?;
            picture.upgrade().filter(|_| *then == stamp)
        };
        if let Some(picture) = known() {
            return Ok(picture);
        }
        // One that is packed beside needs no pixels, unless somebody asks.
        let (size, texture) = match packed_size(file) {
            Some(size) => (size, None),
            None => {
                let texture = decode_texture(&import::read(file, MAX_FILE_BYTES)?)?;
                ([texture.width, texture.height], Some(texture))
            }
        };
        // Another thread may have read it in the meantime.
        if let Some(picture) = known() {
            return Ok(picture);
        }
        let picture = Arc::new(Self::new(size, texture, Some(file.to_owned())));
        let mut known = lock(&KNOWN);
        known.retain(|_, (_, picture)| picture.strong_count() > 0);
        known.insert(file.to_owned(), (stamp, Arc::downgrade(&picture)));
        Ok(picture)
    }

    pub fn white() -> Arc<Self> {
        WHITE.clone()
    }

    /// Another number for each picture there ever was.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Whether the pixels can be read again, and so be let go of.
    pub fn is_file(&self) -> bool {
        self.file.is_some()
    }

    /// The picture as graphics cards take it, when the game was built with it;
    /// it is read each time.
    pub fn packed(&self, meaning: Meaning) -> Option<Result<Packed>> {
        let file = self.file.as_ref()?;
        // Normals that a shader of the game looks at are kept as numbers.
        let ways: &[Meaning] = match meaning {
            Meaning::Normals => &[Meaning::Normals, Meaning::Numbers],
            _ => &[meaning],
        };
        let mut ways = ways.iter();
        let meaning = ways.find(|meaning| beside(file, **meaning).is_file())?;
        Some(Packed::read(file, *meaning))
    }

    /// The pixels; read from the file again once they were let go of.
    pub fn pixels(&self) -> Result<Arc<Texture>> {
        let mut pixels = lock(&self.pixels);
        if let Some(pixels) = &*pixels {
            return Ok(pixels.clone());
        }
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| Error("a picture has no pixels".into()))?;
        let named = |error: Error| Error(format!("{}: {error}", file.display()));
        let bytes = import::read(file, MAX_FILE_BYTES).map_err(named)?;
        let read = Arc::new(decode_texture(&bytes).map_err(named)?);
        *pixels = Some(read.clone());
        Ok(read)
    }

    /// The graphics card has the picture: let go of the pixels, when the
    /// file has them.
    pub fn release(&self) {
        if self.is_file() {
            *lock(&self.pixels) = None;
        }
    }

    /// Whether the pixels are in memory.
    pub fn is_held(&self) -> bool {
        lock(&self.pixels).is_some()
    }

    /// Bytes of the pixels, in memory or not.
    pub fn payload_bytes(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize * 4
    }

    pub(crate) fn validate(&self) -> Result<()> {
        // A file was checked when it was read.
        match (&self.file, &*lock(&self.pixels)) {
            (None, Some(pixels)) => pixels.validate(),
            _ => Ok(()),
        }
    }
}

impl From<Texture> for Picture {
    fn from(texture: Texture) -> Self {
        Self::new([texture.width, texture.height], Some(texture), None)
    }
}

impl From<Texture> for Arc<Picture> {
    fn from(texture: Texture) -> Self {
        Arc::new(texture.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, shade: u8, width: u32) {
        let image = image::RgbaImage::from_pixel(width, 2, image::Rgba([shade, 0, 0, 255]));
        image.save(path).unwrap();
    }

    #[test]
    fn a_file_is_one_picture_and_its_pixels_come_back() {
        let path = std::env::temp_dir().join(format!("axiom-picture-{}.png", std::process::id()));
        write(&path, 10, 2);
        let picture = Picture::read(&path).unwrap();
        assert!(Arc::ptr_eq(&picture, &Picture::read(&path).unwrap()));
        assert_eq!((picture.size(), picture.payload_bytes()), ([2, 2], 16));
        picture.release();
        assert!(!picture.is_held());
        // Still the same one: nobody reads the file for it.
        assert!(Arc::ptr_eq(&picture, &Picture::read(&path).unwrap()));
        assert!(!picture.is_held());
        assert_eq!(picture.pixels().unwrap().rgba[0], 10);
        // Another file of the name is another picture.
        write(&path, 20, 3);
        let other = Picture::read(&path).unwrap();
        assert_ne!(other.id(), picture.id());
        assert_eq!(other.size(), [3, 2]);
        other.release();
        std::fs::remove_file(&path).unwrap();
        let error = other.pixels().unwrap_err().0;
        assert!(error.contains("axiom-picture"), "{error}");
        assert!(Picture::read(&path).is_err());
    }

    #[test]
    fn a_picture_without_a_file_keeps_its_pixels() {
        let white = Picture::white();
        white.release();
        assert_eq!(white.pixels().unwrap().rgba, [255; 4]);
        let wrong = Picture::from(Texture {
            width: 2,
            height: 2,
            rgba: vec![0; 3],
        });
        assert!(wrong.validate().is_err());
    }
}
