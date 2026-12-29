//! Drawing UI Documents: a glyph atlas for text (the editor's Ubuntu font,
//! with Cyrillic) and the screen-space batches the renderer draws over
//! the finished image. Hosts keep one [`UiDocuments`] per view.
use crate::effects::{EffectComponents, PanelScale, UiDocumentSettings};
use crate::jobs::Job;
use crate::media::DocumentState;
use crate::ui_document::beside;
use crate::ui_document::{UiDraw, UiFrame, UiTree};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont};
use axiom_assets::Texture;
use axiom_core::{Error, Result};
use axiom_render::effects::{ScreenBatch, ScreenVertex};
use axiom_render::gpu3d::Renderer3d;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const ATLAS: u32 = 1024;
/// Largest rasterized glyph size (bigger text is scaled up).
const MAX_GLYPH_PX: f32 = 128.0;

#[derive(Debug, Clone, Copy)]
struct Glyph {
    /// Atlas pixels (x, y, width, height); empty for spaces.
    cell: [u32; 4],
    /// Offset of the bitmap from the pen at the baseline.
    offset: [f32; 2],
}

/// A glyph atlas filled on demand.
pub struct FontAtlas {
    font: FontArc,
    /// For letters the font lacks, in this order.
    fallbacks: Vec<FontArc>,
    texture: Texture,
    glyphs: BTreeMap<(char, u32), Glyph>,
    /// Shelf packing: cursor and current row height.
    cursor: [u32; 2],
    row: u32,
    /// The texture changed since the last upload.
    dirty: bool,
    /// Rows of the texture that changed since then.
    rows: std::ops::Range<u32>,
}

impl Default for FontAtlas {
    fn default() -> Self {
        Self::new()
    }
}

/// A glyph's rectangle (x, y, w, h) and its atlas UV corners.
pub(crate) type GlyphBox = ([f32; 4], [[f32; 2]; 2]);

impl FontAtlas {
    pub fn new() -> Self {
        let bundled = |bytes| FontArc::try_from_slice(bytes).expect("bundled font");
        Self::with_fonts(
            bundled(epaint_default_fonts::UBUNTU_LIGHT),
            vec![bundled(epaint_default_fonts::HACK_REGULAR)],
        )
    }

    /// The letters of a font of the project; the bundled ones stand in for
    /// those it lacks.
    fn with_font(font: FontArc) -> Self {
        let Self {
            font: own,
            fallbacks: mut others,
            ..
        } = Self::new();
        others.insert(0, own);
        Self::with_fonts(font, others)
    }

    fn with_fonts(font: FontArc, fallbacks: Vec<FontArc>) -> Self {
        Self {
            font,
            fallbacks,
            texture: Texture {
                width: ATLAS,
                height: ATLAS,
                rgba: vec![0; (ATLAS * ATLAS * 4) as usize],
            },
            glyphs: BTreeMap::new(),
            cursor: [1, 1],
            row: 0,
            dirty: true,
            rows: 0..ATLAS,
        }
    }

    fn font_for(&self, character: char) -> &FontArc {
        let has = |font: &&FontArc| font.glyph_id(character).0 != 0;
        std::iter::once(&self.font)
            .chain(&self.fallbacks)
            .find(has)
            .unwrap_or(&self.font)
    }

    /// Width and line height of one line of text at `size` pixels.
    pub fn measure(&self, text: &str, size: f32) -> [f32; 2] {
        let scaled = self.font.as_scaled(PxScale::from(size));
        let mut width = 0.0;
        let mut previous = None;
        for character in text.chars() {
            let font = self.font_for(character).as_scaled(PxScale::from(size));
            let id = font.glyph_id(character);
            if let Some(previous) = previous {
                width += scaled.kern(previous, id);
            }
            width += font.h_advance(id);
            previous = Some(id);
        }
        [
            width,
            (scaled.ascent() - scaled.descent() + scaled.line_gap()).ceil(),
        ]
    }

    fn glyph(&mut self, character: char, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&(character, px)) {
            return Some(*glyph);
        }
        let font = self.font_for(character).clone();
        let scale = PxScale::from(px as f32);
        let glyph = font
            .glyph_id(character)
            .with_scale_and_position(scale, ab_glyph::point(0.0, 0.0));
        let made = match font.outline_glyph(glyph) {
            None => Glyph {
                cell: [0; 4],
                offset: [0.0; 2],
            },
            Some(outline) => {
                let bounds = outline.px_bounds();
                let width = bounds.width().ceil() as u32 + 1;
                let height = bounds.height().ceil() as u32 + 1;
                if width + 2 > ATLAS || height + 2 > ATLAS {
                    return None;
                }
                if self.cursor[0] + width + 1 > ATLAS {
                    self.cursor = [1, self.cursor[1] + self.row + 1];
                    self.row = 0;
                }
                if self.cursor[1] + height + 1 > ATLAS {
                    return None;
                }
                let [x0, y0] = self.cursor;
                let texture = &mut self.texture;
                outline.draw(|x, y, coverage| {
                    let (x, y) = (x0 + x, y0 + y);
                    if x < ATLAS && y < ATLAS {
                        let at = ((y * ATLAS + x) * 4) as usize;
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

    /// Forget every glyph (the atlas is full).
    fn clear(&mut self) {
        self.texture.rgba.fill(0);
        self.glyphs.clear();
        self.cursor = [1, 1];
        self.row = 0;
        self.touch(0..ATLAS);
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
        let px = raster.round().clamp(1.0, MAX_GLYPH_PX) as u32;
        let stretch = size / px as f32;
        let main = self.font.clone();
        let scaled = main.as_scaled(PxScale::from(size));
        let baseline = origin[1] + scaled.ascent();
        let mut pen = origin[0];
        let mut previous = None;
        let mut out = Vec::new();
        for character in text.chars() {
            let face = self.font_for(character).clone();
            let font = face.as_scaled(PxScale::from(size));
            let id = font.glyph_id(character);
            if let Some(previous) = previous {
                pen += scaled.kern(previous, id);
            }
            previous = Some(id);
            let advance = font.h_advance(id);
            if !character.is_whitespace() {
                let glyph = self.glyph(character, px)?;
                if glyph.cell[2] > 0 {
                    let [x, y, w, h] = glyph.cell.map(|v| v as f32);
                    let mut left = pen + glyph.offset[0] * stretch;
                    let mut top = baseline + glyph.offset[1] * stretch;
                    if snap {
                        left = left.round();
                        top = top.round();
                    }
                    let atlas = ATLAS as f32;
                    out.push((
                        [left, top, w * stretch, h * stretch],
                        [[x / atlas, y / atlas], [(x + w) / atlas, (y + h) / atlas]],
                    ));
                }
            }
            pen += advance;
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

    /// Forget every glyph (the atlas is full).
    pub(crate) fn reset(&mut self) {
        self.clear();
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.touch(0..ATLAS);
    }
}

/// Largest font file and most fonts of a view.
const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FONTS: usize = 16;

struct FontSlot {
    path: String,
    atlas: FontAtlas,
    handle: Option<u32>,
    /// The file is being read; the bundled font stands in.
    job: Option<Job<FontArc>>,
}

/// The fonts texts name, each with its atlas. Slot 0 is the bundled one.
#[derive(Default)]
pub(crate) struct Fonts {
    root: PathBuf,
    slots: Vec<FontSlot>,
    errors: Vec<String>,
}

fn read_font(root: &Path, path: &str) -> Result<FontArc> {
    let file = axiom_assets::resolve_file(root, Path::new(path))?;
    let told = |error: std::io::Error| Error(error.to_string());
    if std::fs::metadata(&file).map_err(told)?.len() > MAX_FONT_BYTES {
        return Err(Error("the font file is too large".into()));
    }
    let bytes = std::fs::read(&file).map_err(told)?;
    FontArc::try_from_vec(bytes).map_err(|_| Error("not a TTF or OTF font".into()))
}

impl Fonts {
    pub fn set_root(&mut self, root: &Path) {
        if self.root != root {
            self.root = root.to_path_buf();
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
                job: None,
            });
        }
        if let Some(known) = self.slots.iter().position(|slot| slot.path == path) {
            return known;
        }
        if self.slots.len() >= MAX_FONTS {
            return 0;
        }
        let (root, name) = (self.root.clone(), path.to_owned());
        self.slots.push(FontSlot {
            path: path.to_owned(),
            atlas: FontAtlas::new(),
            handle: None,
            job: Some(Job::start(move || read_font(&root, &name))),
        });
        self.slots.len() - 1
    }

    pub fn atlas(&mut self, slot: usize) -> &mut FontAtlas {
        &mut self.slots[slot].atlas
    }

    /// Take in fonts that were read. True: texts look different now.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for slot in &mut self.slots {
            let Some(done) = slot.job.as_ref().and_then(Job::take) else {
                continue;
            };
            slot.job = None;
            match done {
                Ok(font) => {
                    slot.atlas = FontAtlas::with_font(font);
                    changed = true;
                }
                Err(error) => self.errors.push(format!("the font {}: {error}", slot.path)),
            }
        }
        changed
    }

    /// Wait for the fonts that are being read. True: some came.
    pub fn settle(&mut self) -> bool {
        let jobs = self.slots.iter().filter_map(|slot| slot.job.as_ref());
        jobs.for_each(Job::settle);
        self.poll()
    }

    /// Put the letters that are new on the graphics card.
    pub fn upload(&mut self, renderer: &mut dyn axiom_render::gpu3d::TextureTaker) -> Result<()> {
        for slot in &mut self.slots {
            let rows = slot.atlas.rows.clone();
            if slot.atlas.take_dirty() {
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

    /// Every atlas empty again: one was full.
    pub fn reset(&mut self) {
        self.slots.iter_mut().for_each(|slot| slot.atlas.reset());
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
        std::mem::take(&mut self.errors)
    }
}

fn quad(out: &mut Vec<ScreenVertex>, rect: [f32; 4], uv: [[f32; 2]; 2], color: [f32; 4]) {
    let [x, y, w, h] = rect;
    let [[u0, v0], [u1, v1]] = uv;
    let v = |px, py, u, v| ScreenVertex {
        position: [px, py],
        uv: [u, v],
        color,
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
        for attempt in 0..2 {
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
            if !full || attempt == 1 {
                break;
            }
            atlas.clear();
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
