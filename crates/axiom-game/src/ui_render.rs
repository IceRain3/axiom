//! Drawing UI Documents: a glyph atlas for text (the editor's Ubuntu font,
//! with Cyrillic) and the screen-space batches the renderer draws over
//! the finished image. Hosts keep one [`UiDocuments`] per view.
use crate::effects::{EffectComponents, PanelScale, UiDocumentSettings};
use crate::media::DocumentState;
use crate::ui_document::beside;
use crate::ui_document::{UiDraw, UiFrame, UiTree};
use crate::ui_text::{Book, Face, Letter, Style, BOLD};
use ab_glyph::{Font, PxScale};
use axiom_assets::Texture;
use axiom_core::{Error, Result};
use axiom_render::effects::{ScreenBatch, ScreenVertex};
use axiom_render::gpu3d::Renderer3d;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ATLAS: u32 = 1024;
/// An atlas that is full gets twice as large, up to this.
const MAX_ATLAS: u32 = 4096;
/// Largest rasterized glyph size (bigger text is scaled up).
pub(crate) const MAX_GLYPH_PX: f32 = 512.0;
/// Letters begin a hair beside the edges of pixels: the rasterizer loses
/// strokes that are exactly on them (the "1" of some fonts at 6 and 12).
const ASIDE: f32 = 1.0 / 64.0;

#[derive(Debug, Clone, Copy)]
struct Glyph {
    /// Atlas pixels (x, y, width, height); empty for spaces.
    cell: [u32; 4],
    /// Offset of the bitmap from the pen at the baseline.
    offset: [f32; 2],
}

/// A white spot every atlas has in its corner: plain colours are drawn with
/// the letters.
/// Its side is this part of that of the atlas, so it is always at one place.
const SPOT: u32 = 256;
pub(crate) const WHITE: [f32; 2] = [2.0 / ATLAS as f32; 2];

/// A glyph atlas filled on demand.
pub struct FontAtlas {
    face: Arc<Face>,
    texture: Texture,
    glyphs: BTreeMap<(char, u32), Glyph>,
    /// Shelf packing: cursor and current row height.
    cursor: [u32; 2],
    row: u32,
    /// The texture changed since the last upload.
    dirty: bool,
    /// Rows of the texture that changed since then.
    rows: std::ops::Range<u32>,
    /// How often it was emptied: letters are at other places after that.
    pub(crate) emptied: u64,
}

impl Default for FontAtlas {
    fn default() -> Self {
        Self::new()
    }
}

/// A letter of an interface: its rectangle, its place in the atlas, how far
/// its upper edge leans to the right, and its style.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LetterBox {
    pub rect: [f32; 4],
    pub uv: [[f32; 2]; 2],
    pub lean: f32,
    pub style: u16,
    /// Its pixels in the atlas, when they are meant to be those of the
    /// screen.
    pub pixels: Option<[f32; 2]>,
}

/// A glyph's rectangle (x, y, w, h) and its atlas UV corners.
pub(crate) type GlyphBox = ([f32; 4], [[f32; 2]; 2]);

impl FontAtlas {
    /// Of the font that comes with the engine.
    pub fn new() -> Self {
        Self::of(Face::bundled())
    }

    pub(crate) fn of(face: Arc<Face>) -> Self {
        let mut atlas = Self {
            face,
            texture: Texture {
                width: ATLAS,
                height: ATLAS,
                rgba: Vec::new(),
            },
            glyphs: BTreeMap::new(),
            cursor: [1, 1],
            row: 0,
            dirty: true,
            rows: 0..ATLAS,
            emptied: 0,
        };
        atlas.clear();
        atlas
    }

    pub(crate) fn face(&self) -> &Face {
        &self.face
    }

    /// Width and line height of one line of text at `size` pixels.
    pub fn measure(&self, text: &str, size: f32) -> [f32; 2] {
        self.face.measure(text, size)
    }

    fn glyph(&mut self, character: char, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(character, px)) {
            return Some(*glyph);
        }
        let (font, id) = self.face.pick(character);
        let scale = PxScale::from(px as f32);
        let side = self.texture.width;
        let glyph = id.with_scale_and_position(scale, ab_glyph::point(ASIDE, ASIDE));
        let made = match self.face.font(font).outline_glyph(glyph) {
            None => Glyph {
                cell: [0; 4],
                offset: [0.0; 2],
            },
            Some(outline) => {
                let bounds = outline.px_bounds();
                let width = bounds.width().ceil() as u32 + 1;
                let height = bounds.height().ceil() as u32 + 1;
                if width + 2 > side || height + 2 > side {
                    return None;
                }
                if self.cursor[0] + width + 1 > side {
                    self.cursor = [1, self.cursor[1] + self.row + 1];
                    self.row = 0;
                }
                if self.cursor[1] + height + 1 > side {
                    return None;
                }
                let [x0, y0] = self.cursor;
                let texture = &mut self.texture;
                outline.draw(|x, y, coverage| {
                    let (x, y) = (x0 + x, y0 + y);
                    if x < side && y < side {
                        let at = ((y * side + x) * 4) as usize;
                        let alpha = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
                        texture.rgba[at..at + 4].copy_from_slice(&[255, 255, 255, alpha]);
                    }
                });
                self.cursor[0] += width + 1;
                self.row = self.row.max(height);
                self.touch(y0..y0 + height);
                Glyph {
                    cell: [x0, y0, width, height],
                    offset: [bounds.min.x, bounds.min.y],
                }
            }
        };
        self.glyphs.insert((character, px), made);
        Some(made)
    }

    /// Forget every glyph.
    fn clear(&mut self) {
        let side = self.texture.width;
        self.texture.rgba.clear();
        self.texture.rgba.resize((side * side * 4) as usize, 0);
        for y in 0..side / SPOT {
            let from = (y * side * 4) as usize;
            self.texture.rgba[from..from + (side / SPOT) as usize * 4].fill(255);
        }
        self.glyphs.clear();
        self.cursor = [side / SPOT + 1, 1];
        self.row = side / SPOT;
        self.emptied += 1;
        self.touch(0..self.texture.height);
    }

    /// Glyph boxes of one line of text in its own units (top-left at
    /// `origin`, y down) at `size`, rasterized at `raster` pixels: (box
    /// [x, y, w, h], atlas uv [min, max]). None when the atlas is full.
    pub(crate) fn glyph_boxes(
        &mut self,
        text: &str,
        origin: [f32; 2],
        size: f32,
        raster: f32,
        snap: bool,
    ) -> Option<Vec<GlyphBox>> {
        let letters = self.face.plain(text, size);
        let line = [origin[0], origin[1] + self.face.ascent(size)];
        let boxes = self.letter_boxes(&letters, &[], line, raster / size.max(1e-3))?;
        let place = |own: LetterBox| {
            let [mut x, mut y, w, h] = own.rect;
            if snap {
                (x, y) = (x.round(), y.round());
            }
            ([x, y, w, h], own.uv)
        };
        Some(boxes.into_iter().map(place).collect())
    }

    /// The same of letters that have their places on a line that begins at
    /// `from`; a unit is `scale` pixels.
    pub(crate) fn letter_boxes(
        &mut self,
        letters: &[Letter],
        styles: &[Style],
        from: [f32; 2],
        scale: f32,
    ) -> Option<Vec<LetterBox>> {
        let mut out = Vec::with_capacity(letters.len());
        for letter in letters {
            if letter.character.is_whitespace() {
                continue;
            }
            let wanted = (letter.scale * scale).round();
            let px = wanted.clamp(6.0, MAX_GLYPH_PX) as u32;
            let stretch = letter.scale / px as f32;
            let glyph = self.glyph(letter.character, px)?;
            if glyph.cell[2] == 0 {
                continue;
            }
            let side = self.texture.width as f32;
            let [x, y, w, h] = glyph.cell.map(|v| v as f32);
            let left = from[0] + letter.x + glyph.offset[0] * stretch;
            let top = from[1] + glyph.offset[1] * stretch;
            let style = styles.get(usize::from(letter.style));
            let style = style.copied().unwrap_or_default();
            let lean = if style.italic { 0.2 } else { 0.0 };
            let mut own = LetterBox {
                rect: [left, top, w * stretch, h * stretch],
                uv: [[x / side, y / side], [(x + w) / side, (y + h) / side]],
                lean: h * stretch * lean,
                style: letter.style,
                pixels: (px as f32 == wanted).then_some([w, h]),
            };
            // What is under the line leans to the left.
            own.rect[0] -= (top + h * stretch - from[1]) * lean;
            out.push(own);
            if style.bold {
                own.rect[0] += letter.scale * BOLD;
                out.push(own);
            }
        }
        Some(out)
    }

    /// Quads of one line of text with its top-left corner at `origin`.
    fn text(
        &mut self,
        text: &str,
        origin: [f32; 2],
        size: f32,
        color: [f32; 4],
        out: &mut Vec<ScreenVertex>,
    ) -> bool {
        let Some(boxes) = self.glyph_boxes(text, origin, size, size, true) else {
            return false;
        };
        for (rect, uv) in boxes {
            quad(out, rect, uv, color);
        }
        true
    }

    /// The atlas image (uploaded by hosts when [`Self::take_dirty`]).
    pub(crate) fn texture(&self) -> &Texture {
        &self.texture
    }

    /// Whether the atlas changed since the last call.
    pub(crate) fn take_dirty(&mut self) -> bool {
        self.rows = 0..0;
        std::mem::take(&mut self.dirty)
    }

    fn touch(&mut self, rows: std::ops::Range<u32>) {
        let all = &mut self.rows;
        *all = if all.start >= all.end {
            rows
        } else {
            all.start.min(rows.start)..all.end.max(rows.end)
        };
        self.dirty = true;
    }

    /// The atlas is full: a larger one (true), or an empty one.
    pub(crate) fn reset(&mut self) -> bool {
        let side = (self.texture.width * 2).min(MAX_ATLAS);
        let grown = side > self.texture.width;
        (self.texture.width, self.texture.height) = (side, side);
        self.clear();
        grown
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.touch(0..self.texture.height);
    }
}

/// Most fonts of a view.
const MAX_FONTS: usize = 16;

struct FontSlot {
    path: String,
    atlas: FontAtlas,
    handle: Option<u32>,
    /// The side of the atlas on the card.
    side: u32,
    /// The file is being read; the bundled font stands in.
    waits: bool,
}

/// The fonts texts name, each with its atlas. Slot 0 is the bundled one.
#[derive(Default)]
pub(crate) struct Fonts {
    book: Option<Arc<Book>>,
    root: PathBuf,
    slots: Vec<FontSlot>,
    errors: Vec<String>,
}

impl Fonts {
    pub fn set_root(&mut self, root: &Path) {
        if self.root != root {
            self.root = root.to_path_buf();
            self.book = None;
            // Fonts of another project; their textures go with `unload`.
            self.slots.truncate(1);
        }
    }

    /// The slot of a font by its path (empty: the bundled one).
    pub fn slot(&mut self, path: &str) -> usize {
        if self.slots.is_empty() {
            self.slots.push(FontSlot {
                path: String::new(),
                atlas: FontAtlas::new(),
                handle: None,
                side: 0,
                waits: false,
            });
        }
        if let Some(known) = self.slots.iter().position(|slot| slot.path == path) {
            return known;
        }
        if self.slots.len() >= MAX_FONTS {
            return 0;
        }
        let book = self.book.get_or_insert_with(|| Book::of(&self.root));
        let face = book.face(path, false);
        self.errors.extend(told(book, path));
        self.slots.push(FontSlot {
            path: path.to_owned(),
            waits: face.is_none(),
            atlas: face.map_or_else(FontAtlas::new, FontAtlas::of),
            handle: None,
            side: 0,
        });
        self.slots.len() - 1
    }

    pub fn atlas(&mut self, slot: usize) -> &mut FontAtlas {
        &mut self.slots[slot].atlas
    }

    /// Take in fonts that were read. True: texts look different now.
    pub fn poll(&mut self) -> bool {
        self.take_in(false)
    }

    /// Wait for the fonts that are being read. True: some came.
    pub fn settle(&mut self) -> bool {
        self.take_in(true)
    }

    fn take_in(&mut self, wait: bool) -> bool {
        let Some(book) = &self.book else {
            return false;
        };
        let mut changed = false;
        for slot in self.slots.iter_mut().filter(|slot| slot.waits) {
            let Some(face) = book.face(&slot.path, wait) else {
                continue;
            };
            slot.waits = false;
            let error = told(book, &slot.path);
            if error.is_none() {
                slot.atlas = FontAtlas::of(face);
                changed = true;
            }
            self.errors.extend(error);
        }
        changed
    }

    /// Put the letters that are new on the graphics card.
    pub fn upload(&mut self, renderer: &mut dyn axiom_render::gpu3d::TextureTaker) -> Result<()> {
        for slot in &mut self.slots {
            let rows = slot.atlas.rows.clone();
            let side = slot.atlas.texture().width;
            if slot.atlas.take_dirty() {
                if slot.side != side {
                    // Another texture for one that grew.
                    if let Some(handle) = slot.handle.take() {
                        renderer.unload_effect_texture(handle)?;
                    }
                    slot.side = side;
                }
                match slot.handle {
                    // A new letter is some rows, not four megabytes.
                    Some(handle) => {
                        renderer.update_effect_texture(handle, slot.atlas.texture(), rows)?
                    }
                    None => {
                        let handle = renderer.upload_effect_texture(slot.atlas.texture())?;
                        slot.handle = Some(handle);
                    }
                }
            }
        }
        Ok(())
    }

    /// The texture of a font that was used.
    pub fn known(&self, path: &str) -> Option<u32> {
        let mut slots = self.slots.iter();
        let slot = slots.find(|slot| slot.path == path);
        slot.or(self.slots.first())?.handle
    }

    pub fn handle(&self, slot: usize) -> Option<u32> {
        self.slots.get(slot)?.handle
    }

    /// An atlas was full: a larger one.
    pub fn reset(&mut self, slot: usize) -> bool {
        let slot = self.slots.get_mut(slot);
        slot.is_some_and(|slot| slot.atlas.reset())
    }

    /// Forget the GPU textures (a new renderer).
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        for slot in &mut self.slots {
            if let Some(handle) = slot.handle.take() {
                let _ = renderer.unload_effect_texture(handle);
            }
            slot.atlas.mark_dirty();
        }
    }

    pub fn take_errors(&mut self) -> Vec<String> {
        let mut errors = std::mem::take(&mut self.errors);
        errors.extend(crate::ui_text::take_lacking());
        errors
    }
}

fn told(book: &Book, path: &str) -> Option<String> {
    let error = book.error(path)?;
    Some(format!("the font {path}: {error}"))
}

fn quad(out: &mut Vec<ScreenVertex>, rect: [f32; 4], uv: [[f32; 2]; 2], color: [f32; 4]) {
    let [x, y, w, h] = rect;
    let [[u0, v0], [u1, v1]] = uv;
    let v = |px, py, u, v| ScreenVertex {
        position: [px, py],
        uv: [u, v],
        color,
        mask: [0.5; 2],
    };
    let (a, b, c, d) = (
        v(x, y, u0, v0),
        v(x + w, y, u1, v0),
        v(x + w, y + h, u1, v1),
        v(x, y + h, u0, v1),
    );
    out.extend_from_slice(&[a, b, c, a, c, d]);
}

struct Document {
    id: u32,
    settings: UiDocumentSettings,
    tree: Option<UiTree>,
    /// The files read (document and style sheets) and their times.
    files: Vec<(String, Option<std::time::SystemTime>)>,
    /// The last layout (hit tests) and its scale.
    frame: UiFrame,
}

/// The scene's UI Documents for one view: parsed trees, the glyph atlas
/// and loaded images.
#[derive(Default)]
pub struct UiDocuments {
    documents: Vec<Document>,
    atlas: Option<FontAtlas>,
    atlas_handle: Option<u32>,
    images: BTreeMap<String, Option<u32>>,
    root: PathBuf,
    /// When the files were last checked for edits.
    checked: Option<std::time::Instant>,
}

/// Read a project file under `root`.
fn read(root: &Path, path: &str) -> Result<String> {
    let file = axiom_assets::resolve_file(root, Path::new(path))?;
    let bytes = std::fs::read(&file).map_err(|error| Error(format!("{path}: {error}")))?;
    if bytes.len() > crate::ui_document::MAX_SOURCE_BYTES {
        return Err(Error(format!("{path}: the file is too large")));
    }
    String::from_utf8(bytes).map_err(|_| Error(format!("{path}: not UTF-8 text")))
}

impl UiDocuments {
    /// Parse the documents the components name; returns a message for
    /// each that fails (it then draws nothing).
    pub fn load(&mut self, root: &Path, components: &EffectComponents) -> Vec<String> {
        let current: BTreeMap<u32, &UiDocumentSettings> = self
            .documents
            .iter()
            .map(|document| (document.id, &document.settings))
            .collect();
        let wanted: BTreeMap<u32, &UiDocumentSettings> = components
            .ui_documents
            .iter()
            .map(|(id, s)| (*id, s))
            .collect();
        // Edited files are read again (checked at most twice a second).
        let now = std::time::Instant::now();
        let check = self
            .checked
            .is_none_or(|at| now.duration_since(at).as_millis() >= 500);
        let edited = check && {
            self.checked = Some(now);
            self.documents.iter().any(|document| {
                document
                    .files
                    .iter()
                    .any(|(path, stamp)| crate::effects::file_stamp(root, path) != *stamp)
            })
        };
        if current == wanted && self.root == root && !edited {
            return Vec::new();
        }
        self.root = root.to_path_buf();
        let mut errors = Vec::new();
        self.documents = components
            .ui_documents
            .iter()
            .map(|(&id, settings)| {
                let files = std::cell::RefCell::new(Vec::new());
                let tree = if settings.source.is_empty() {
                    None
                } else {
                    let stamp =
                        |path: &str| (path.to_owned(), crate::effects::file_stamp(root, path));
                    files.borrow_mut().push(stamp(&settings.source));
                    let parsed = read(root, &settings.source).and_then(|source| {
                        UiTree::parse(&source, |sheet| {
                            let path = beside(&settings.source, sheet);
                            files.borrow_mut().push(stamp(&path));
                            read(root, &path).ok()
                        })
                    });
                    match parsed {
                        Ok(tree) => Some(tree),
                        Err(error) => {
                            errors.push(format!("UI Document {}: {error}", settings.source));
                            None
                        }
                    }
                };
                Document {
                    id,
                    settings: settings.clone(),
                    tree,
                    files: files.into_inner(),
                    frame: UiFrame::default(),
                }
            })
            .collect();
        self.documents
            .sort_by_key(|document| (document.settings.sort_order, document.id));
        errors
    }

    /// Reparse every document (a file changed).
    pub fn reload(&mut self, root: &Path, components: &EffectComponents) -> Vec<String> {
        self.documents.clear();
        self.images.clear();
        self.load(root, components)
    }

    pub fn is_empty(&self) -> bool {
        self.documents
            .iter()
            .all(|document| document.tree.is_none())
    }

    fn scale(settings: &UiDocumentSettings, size: [u32; 2]) -> f32 {
        match settings.scale_mode {
            PanelScale::ConstantPixelSize => settings.scale,
            PanelScale::ScaleWithScreenSize => {
                size[0] as f32 / settings.reference_resolution[0].max(1) as f32
            }
        }
    }

    /// Lay out the documents for a `size` view and queue them on the
    /// renderer's screen layer. `state` gives script changes, `shown`
    /// whether a document's object is shown.
    pub fn draw<'s>(
        &mut self,
        renderer: &mut Renderer3d,
        size: [u32; 2],
        pointer: Option<[f32; 2]>,
        state: impl Fn(u32) -> Option<&'s DocumentState>,
        shown: impl Fn(u32) -> bool,
    ) -> Result<()> {
        if self.is_empty() {
            return Ok(());
        }
        let atlas = self.atlas.get_or_insert_with(FontAtlas::new);
        let view = [size[0] as f32, size[1] as f32];
        for document in &mut self.documents {
            document.frame = match &document.tree {
                Some(tree) if shown(document.id) => {
                    let measure = |text: &str, size: f32| atlas.measure(text, size);
                    tree.layout(
                        view,
                        Self::scale(&document.settings, size),
                        state(document.id),
                        pointer,
                        &measure,
                    )
                }
                _ => UiFrame::default(),
            };
        }
        // Images used by the documents.
        let paths: Vec<(String, String)> = self
            .documents
            .iter()
            .flat_map(|document| {
                document
                    .frame
                    .draws
                    .iter()
                    .filter_map(move |draw| match draw {
                        UiDraw::Image { path, .. } => {
                            Some((document.settings.source.clone(), path.clone()))
                        }
                        _ => None,
                    })
            })
            .collect();
        for (source, path) in paths {
            if self.images.contains_key(&path) || self.images.len() >= 64 {
                continue;
            }
            let handle = [beside(&source, &path), path.clone()]
                .iter()
                .find_map(|candidate| {
                    let file = axiom_assets::resolve_file(&self.root, Path::new(candidate)).ok()?;
                    let bytes = std::fs::read(file).ok()?;
                    let texture = axiom_assets::decode_texture(&bytes).ok()?;
                    renderer.upload_effect_texture(&texture).ok()
                });
            self.images.insert(path, handle);
        }
        let mut batches = Vec::new();
        for attempt in 0..4 {
            batches.clear();
            let atlas = self.atlas.as_mut().expect("atlas");
            let mut full = false;
            for document in &self.documents {
                fill(
                    &document.frame,
                    atlas,
                    &self.images,
                    &mut batches,
                    &mut full,
                );
            }
            if !full || attempt == 3 {
                break;
            }
            atlas.reset();
        }
        let atlas = self.atlas.as_mut().expect("atlas");
        if atlas.dirty {
            match self.atlas_handle {
                Some(handle) => renderer.replace_effect_texture(handle, &atlas.texture)?,
                None => self.atlas_handle = Some(renderer.upload_effect_texture(&atlas.texture)?),
            }
            atlas.dirty = false;
        }
        for batch in &mut batches {
            if batch.texture == Some(u32::MAX) {
                batch.texture = self.atlas_handle;
            }
        }
        renderer.effects_mut().screen.extend(batches);
        Ok(())
    }

    /// The clickable element under `point` (view pixels), topmost
    /// document first: (object, element name).
    pub fn hit(&self, point: [f32; 2]) -> Option<(u32, String)> {
        self.documents.iter().rev().find_map(|document| {
            let (_, name) = document.frame.hit(point)?;
            Some((document.id, name.to_owned()))
        })
    }

    /// Whether the element `name` of the document on `id` is a Toggle and
    /// its current value.
    pub fn toggle_value(&self, id: u32, name: &str, state: Option<&DocumentState>) -> Option<bool> {
        let document = self.documents.iter().find(|document| document.id == id)?;
        let tree = document.tree.as_ref()?;
        let element = tree.find(name).map(|index| &tree.elements[index])?;
        (element.kind == crate::ui_document::ElementKind::Toggle).then(|| {
            state
                .and_then(|state| state.values.get(name))
                .copied()
                .unwrap_or(element.value)
                > 0.5
        })
    }

    /// Release the GPU textures.
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        if let Some(handle) = self.atlas_handle.take() {
            let _ = renderer.unload_effect_texture(handle);
        }
        for handle in std::mem::take(&mut self.images).into_values().flatten() {
            let _ = renderer.unload_effect_texture(handle);
        }
        if let Some(atlas) = &mut self.atlas {
            atlas.dirty = true;
        }
    }
}

/// Batches for a laid-out document; the atlas texture is `u32::MAX`
/// until the host knows its handle.
fn fill(
    frame: &UiFrame,
    atlas: &mut FontAtlas,
    images: &BTreeMap<String, Option<u32>>,
    batches: &mut Vec<ScreenBatch>,
    full: &mut bool,
) {
    let mut push = |texture: Option<u32>, clip: [f32; 4], vertices: Vec<ScreenVertex>| {
        if vertices.is_empty() {
            return;
        }
        let clip = Some([
            clip[0].max(0.0) as u32,
            clip[1].max(0.0) as u32,
            clip[2].max(0.0).ceil() as u32,
            clip[3].max(0.0).ceil() as u32,
        ]);
        match batches.last_mut() {
            Some(last) if last.texture == texture && last.clip == clip => {
                last.vertices.extend(vertices)
            }
            _ => batches.push(ScreenBatch {
                texture,
                mask: None,
                clip,
                vertices,
            }),
        }
    };
    let everywhere = [0.0, 0.0, 1e6, 1e6];
    for draw in &frame.draws {
        let mut vertices = Vec::new();
        match draw {
            UiDraw::Rect { rect, color } => {
                quad(&mut vertices, *rect, [[0.0, 0.0], [1.0, 1.0]], *color);
                push(None, everywhere, vertices);
            }
            UiDraw::Border { rect, width, color } => {
                let [x, y, w, h] = *rect;
                let t = width.min(w / 2.0).min(h / 2.0);
                for side in [
                    [x, y, w, t],
                    [x, y + h - t, w, t],
                    [x, y + t, t, h - t * 2.0],
                    [x + w - t, y + t, t, h - t * 2.0],
                ] {
                    quad(&mut vertices, side, [[0.0, 0.0], [1.0, 1.0]], *color);
                }
                push(None, everywhere, vertices);
            }
            UiDraw::Image { rect, path, tint } => {
                if let Some(Some(handle)) = images.get(path) {
                    quad(&mut vertices, *rect, [[0.0, 0.0], [1.0, 1.0]], *tint);
                    push(Some(*handle), everywhere, vertices);
                }
            }
            UiDraw::Text {
                origin,
                size,
                color,
                text,
                clip,
            } => {
                if !atlas.text(text, *origin, *size, *color, &mut vertices) {
                    *full = true;
                }
                push(Some(u32::MAX), *clip, vertices);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_atlas_measures_and_rasterizes_latin_and_cyrillic() {
        let mut atlas = FontAtlas::new();
        let [wide, height] = atlas.measure("Привет, мир", 20.0);
        let [narrow, _] = atlas.measure("Hi", 20.0);
        assert!(
            wide > narrow * 3.0 && height > 18.0,
            "{wide} {narrow} {height}"
        );
        let mut quads = Vec::new();
        assert!(atlas.text("Ая z", [10.0, 10.0], 20.0, [1.0; 4], &mut quads));
        // Three visible glyphs, six vertices each.
        assert_eq!(quads.len(), 18);
        assert!(atlas.dirty && atlas.texture.rgba.iter().any(|v| *v > 0));
        assert!(quads
            .iter()
            .all(|v| v.position[0] >= 10.0 && v.position[1] >= 10.0));
        assert_eq!(beside("UI/menu.uxml", "menu.uss"), "UI/menu.uss");
        assert_eq!(beside("UI/Menus/a.uxml", "../style.uss"), "UI/style.uss");
        assert_eq!(beside("a.uxml", "b.uss"), "b.uss");
    }

    /// No letter loses a stroke at any small size, an atlas that is full
    /// grows, and the white spot stays where it is.
    #[test]
    fn letters_are_whole_at_every_size() {
        let mut atlas = FontAtlas::new();
        let mut ink = |character: char, px: u32| {
            let glyph = atlas.glyph(character, px).unwrap();
            let [x, y, w, h] = glyph.cell;
            let side = atlas.texture.width;
            let rows = (y..y + h).flat_map(|y| (x..x + w).map(move |x| (y * side + x) * 4 + 3));
            let sum: u32 = rows
                .map(|at| u32::from(atlas.texture.rgba[at as usize]))
                .sum();
            sum as f32 / 255.0 / (px * px) as f32
        };
        for character in "0123456789lIHTЕГПШ".chars() {
            let whole = ink(character, 90);
            for px in 6..=32 {
                let own = ink(character, px);
                assert!(
                    (own / whole - 1.0).abs() < 0.25,
                    "{character} {px}: {own} {whole}"
                );
            }
        }
        let spot = |atlas: &FontAtlas| {
            let side = atlas.texture.width as f32;
            let at = WHITE.map(|part| (part * side) as u32);
            atlas.texture.rgba[((at[1] * side as u32 + at[0]) * 4 + 3) as usize]
        };
        assert_eq!(spot(&atlas), 255);
        while atlas.glyph('W', 400).is_some() && atlas.glyph('M', 401).is_some() {
            assert!(atlas.reset() || atlas.texture.width == MAX_ATLAS);
            assert_eq!(spot(&atlas), 255);
            if atlas.texture.width == MAX_ATLAS {
                break;
            }
        }
        assert_eq!(atlas.texture.width, MAX_ATLAS);
        assert!(!atlas.reset());
    }

    #[test]
    fn layouts_become_screen_batches() {
        let tree = UiTree::parse(
            r#"<ui:UXML><ui:Button name="go" text="Go" style="width: 100px; height: 30px; background-color: #ff0000;" /></ui:UXML>"#,
            |_| None,
        )
        .unwrap();
        let mut atlas = FontAtlas::new();
        let frame = tree.layout([640.0, 480.0], 1.0, None, None, &|t: &str, s: f32| {
            atlas.measure(t, s)
        });
        let mut batches = Vec::new();
        let mut full = false;
        fill(
            &frame,
            &mut atlas,
            &BTreeMap::new(),
            &mut batches,
            &mut full,
        );
        assert!(!full);
        assert!(batches.iter().any(|batch| batch.texture.is_none()
            && batch
                .vertices
                .iter()
                .any(|v| v.color == [1.0, 0.0, 0.0, 1.0])));
        assert!(batches.iter().any(|batch| batch.texture == Some(u32::MAX)));
        assert_eq!(frame.hit([5.0, 5.0]).map(|(_, name)| name), Some("go"));
    }
}
