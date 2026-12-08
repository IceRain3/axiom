//! Small, bounded image previews decoded away from the editor frame thread.
use super::browser::checked_path;
use egui::{ColorImage, Context, TextureHandle};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TEXTURES: usize = 96;
const PREVIEW_SIZE: u32 = 128;

struct Job {
    path: PathBuf,
    epoch: u64,
    result: mpsc::Receiver<Option<ColorImage>>,
}

#[derive(Default)]
pub(super) struct Thumbnails {
    context: Option<Context>,
    entries: BTreeMap<PathBuf, Option<TextureHandle>>,
    order: VecDeque<PathBuf>,
    pending: Option<Job>,
    epoch: u64,
}

impl Thumbnails {
    pub(super) fn invalidate(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        // Detached tools have their own egui texture managers.
        if self
            .context
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(&old.tex_manager(), &ctx.tex_manager()))
        {
            self.invalidate();
            self.context = Some(ctx.clone());
        }
        if let Some(job) = &self.pending {
            let image = match job.result.try_recv() {
                Ok(image) => image,
                Err(mpsc::TryRecvError::Disconnected) => None,
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(32));
                    return;
                }
            };
            let Some(job) = self.pending.take() else {
                return;
            };
            if job.epoch == self.epoch {
                let texture = image.map(|image| {
                    ctx.load_texture(
                        job.path.display().to_string(),
                        image,
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.insert(job.path, texture);
            }
            ctx.request_repaint();
        }
    }

    fn insert(&mut self, path: PathBuf, texture: Option<TextureHandle>) {
        if self.entries.len() >= MAX_TEXTURES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
        self.order.push_back(path.clone());
        self.entries.insert(path, texture);
    }

    pub(super) fn get(&mut self, ctx: &Context, root: &Path, path: &Path) -> Option<TextureHandle> {
        if let Some(texture) = self.entries.get(path) {
            return texture.clone();
        }
        if self.pending.is_some() {
            return None;
        }
        let root = root.to_path_buf();
        let relative = path.to_path_buf();
        let (sender, receiver) = mpsc::channel();
        let worker_context = ctx.clone();
        let started = std::thread::Builder::new()
            .name("axiom-thumbnail".into())
            .spawn(move || {
                let _ = sender.send(decode(&root, &relative));
                worker_context.request_repaint();
            });
        if started.is_ok() {
            self.pending = Some(Job {
                path: path.to_path_buf(),
                epoch: self.epoch,
                result: receiver,
            });
            ctx.request_repaint_after(Duration::from_millis(32));
        } else {
            self.insert(path.to_path_buf(), None);
        }
        None
    }
}

fn decode(root: &Path, relative: &Path) -> Option<ColorImage> {
    let format = match relative
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => image::ImageFormat::Png,
        "jpg" | "jpeg" => image::ImageFormat::Jpeg,
        "ppm" => image::ImageFormat::Pnm,
        _ => return None,
    };
    let path = checked_path(root, relative, false).ok()?;
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(PREVIEW_SIZE, PREVIEW_SIZE)
        .to_rgba8();
    Some(ColorImage::from_rgba_unmultiplied(
        [rgba.width() as usize, rgba.height() as usize],
        rgba.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonexistent_and_outside_paths_are_not_decoded() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        assert!(decode(&root, Path::new("not_a_real_image.png")).is_none());
        assert!(decode(&root, Path::new("../outside.png")).is_none());
        assert!(decode(&root, Path::new("demo.json")).is_none());
    }
}
