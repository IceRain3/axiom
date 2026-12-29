//! Drawing Canvas (uGUI) objects: Images, Raw Images and Texts with their
//! Shadows and Outlines, clipped by Masks and Rect Mask 2Ds, tinted by
//! their controls' states, and an open Dropdown's list on top.
//! Screen-space canvases go on the renderer's screen layer (after
//! post-processing); world-space canvases are unlit sprites in the scene.
use crate::jobs::Job;
use crate::ui::{RenderMode, UiComponents, UiLayout, UiRect};
use crate::ui_batches::{seen, Batches, Paint, Placed, Region};
use crate::ui_render::{FontAtlas, Fonts, LetterBox, WHITE};
use crate::ui_text::{lines_of, same_shape, Lines, Typed};
use crate::ui_widgets::{
    FillMethod, HorizontalOverflow, ImageType, Said, ShadowSettings, TextSettings,
    VerticalOverflow, WidgetRuntime,
};
use axiom_assets::Texture;
use axiom_core::{Error, Result};
use axiom_render::effects::{EffectBlend, EffectVertex, ScreenLayer, ScreenVertex, SpriteBatch};
use axiom_render::gpu3d::{Renderer3d, TextureTaker};
use axiom_runtime::IdMap;
use glam::{Affine2, Mat4, Vec2, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Texture stand-ins for the glyph atlases until their handles are known:
/// this one for the first font, those below it for the others.
const ATLAS: u32 = u32::MAX;
const LAST_ATLAS: u32 = ATLAS - 63;
/// Most pictures of a painter.
const MAX_IMAGES: usize = 256;
/// Most triangles drawn for the UI per frame.
const MAX_TRIANGLES: usize = axiom_render::effects::MAX_SCREEN_VERTICES / 3;

/// One triangle in canvas drawing space (screen pixels for screen-space
/// canvases, world positions for world-space ones).
#[derive(Debug, Clone, Copy)]
struct Triangle {
    points: [Vec3; 3],
    uv: [[f32; 2]; 3],
    color: [f32; 4],
    texture: Option<u32>,
}

/// Where a rectangle's local units (x right, y down from its top-left
/// corner, canvas units) land.
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: Vec3,
    right: Vec3,
    down: Vec3,
    size: [f32; 2],
}

impl Frame {
    fn point(&self, x: f32, y: f32) -> Vec3 {
        self.origin
            + self.right * (x / self.size[0].max(1e-6))
            + self.down * (y / self.size[1].max(1e-6))
    }
}

#[derive(Default)]
struct Painter {
    /// What the state of its control puts on a graphic.
    tints: BTreeMap<u32, [f32; 4]>,
    /// Of the canvases in the world.
    triangles: Vec<Triangle>,
    /// Of those on the screen, and what is being drawn there now.
    batches: Batches,
    piece: Option<(Paint, [f32; 4])>,
    vertices: Vec<ScreenVertex>,
    pieces: Vec<Piece>,
    /// Where the triangles of each canvas in the world begin, where it is and
    /// its order.
    worlds: Vec<(usize, [f32; 3], i32)>,
    full: bool,
    /// The slot of the font whose atlas is.
    full_at: usize,
}

/// Something thinner than a pixel of the screen covers one: between two
/// pixels' middles it would not be seen at all.
fn keep_thin(corners: &mut [Vec3; 4]) {
    let [a, b, _, d] = *corners;
    for (side, near, far) in [(b - a, [0, 3], [1, 2]), (d - a, [0, 1], [3, 2])] {
        let length = side.length();
        if length >= 1.0 || length <= 0.0 {
            continue;
        }
        let along = side / length;
        for (near, far) in near.into_iter().zip(far) {
            let middle = (corners[near] + corners[far]) * 0.5;
            // Level lines take the pixel they are in, others stay in place.
            let level = |part: f32, at: f32| {
                if part.abs() > 0.999 {
                    at.floor() + 0.5
                } else {
                    at
                }
            };
            let middle = Vec3::new(level(along.x, middle.x), level(along.y, middle.y), middle.z);
            corners[near] = middle - along * 0.5;
            corners[far] = middle + along * 0.5;
        }
    }
}

impl Painter {
    #[allow(clippy::too_many_arguments)]
    fn quad(
        &mut self,
        frame: &Frame,
        rect: [f32; 4],
        uv: [[f32; 2]; 2],
        color: [f32; 4],
        texture: Option<u32>,
        clip: Option<[f32; 4]>,
    ) {
        if color[3] <= 0.0 {
            return;
        }
        let [x, y, w, h] = rect;
        let mut corners = [
            frame.point(x, y),
            frame.point(x + w, y),
            frame.point(x + w, y + h),
            frame.point(x, y + h),
        ];
        if clip.is_some() && w > 0.0 && h > 0.0 {
            keep_thin(&mut corners);
        }
        self.corners(corners, uv, color, texture, clip);
    }

    /// Upper left, upper right, lower right, lower left.
    fn corners(
        &mut self,
        [a, b, c, d]: [Vec3; 4],
        [[u0, v0], [u1, v1]]: [[f32; 2]; 2],
        color: [f32; 4],
        texture: Option<u32>,
        clip: Option<[f32; 4]>,
    ) {
        for (points, uv) in [
            ([a, b, c], [[u0, v0], [u1, v0], [u1, v1]]),
            ([a, c, d], [[u0, v0], [u1, v1], [u0, v1]]),
        ] {
            self.triangle(points, uv, color, texture, clip);
        }
    }

    fn triangle(
        &mut self,
        points: [Vec3; 3],
        uv: [[f32; 2]; 3],
        color: [f32; 4],
        texture: Option<u32>,
        clip: Option<[f32; 4]>,
    ) {
        let count = self.triangles.len() + (self.batches.count + self.vertices.len()) / 3;
        if count >= MAX_TRIANGLES {
            return;
        }
        let Some(clip) = clip else {
            self.triangles.push(Triangle {
                points,
                uv,
                color,
                texture,
            });
            return;
        };
        let paint = match texture {
            None => Paint::Plain,
            Some(font @ LAST_ATLAS..=ATLAS) => Paint::Letters(ATLAS - font),
            Some(handle) => Paint::Picture(handle),
        };
        if self.piece != Some((paint, clip)) {
            self.flush();
            self.piece = Some((paint, clip));
        }
        self.vertices.extend((0..3).map(|i| ScreenVertex {
            position: [points[i].x, points[i].y],
            uv: if paint == Paint::Plain { WHITE } else { uv[i] },
            color,
            mask: [0.5; 2],
        }));
    }

    /// One thing is finished: what comes next is over it.
    fn flush(&mut self) {
        let Some((paint, clip)) = self.piece.take() else {
            return;
        };
        self.pieces.push(Piece {
            paint,
            mask: None,
            clip,
            vertices: std::mem::take(&mut self.vertices),
            placed: Placed::default(),
        });
    }

    /// Everything of one element, finished, seen through the mask above it.
    fn take_pieces(&mut self, mask: Option<Mask>) -> Vec<Piece> {
        self.flush();
        let mut pieces = std::mem::take(&mut self.pieces);
        if let Some(mask) = mask {
            for piece in &mut pieces {
                piece.mask = Some(mask.texture);
                for vertex in &mut piece.vertices {
                    let at = mask.place.transform_point2(Vec2::from(vertex.position));
                    vertex.mask = at.to_array();
                }
            }
        }
        pieces
    }
}

/// The picture of a Mask: what is under it is seen only where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Mask {
    texture: u32,
    /// From the screen to the picture.
    place: Affine2,
}

/// Triangles of an element that are drawn with one thing.
#[derive(Debug)]
struct Piece {
    paint: Paint,
    mask: Option<u32>,
    clip: [f32; 4],
    vertices: Vec<ScreenVertex>,
    placed: Placed,
}

/// An element of a canvas on the screen as it was drawn last.
struct Drawn {
    rect: UiRect,
    clip: [f32; 4],
    mask: Option<Mask>,
    tint: [f32; 4],
    scale: f32,
    pieces: Vec<Piece>,
}

fn intersect(a: Option<[f32; 4]>, b: [f32; 4]) -> [f32; 4] {
    let Some(a) = a else { return b };
    let left = a[0].max(b[0]);
    let top = a[1].max(b[1]);
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    [left, top, (right - left).max(0.0), (bottom - top).max(0.0)]
}

fn multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0] * b[0], a[1] * b[1], a[2] * b[2], a[3] * b[3]]
}

/// Draws a scene's canvases for one view.
#[derive(Default)]
pub struct CanvasPainter {
    fonts: Fonts,
    /// Images by path: (effect texture, pixel size), None when unreadable.
    images: BTreeMap<String, Option<(u32, [u32; 2])>>,
    root: PathBuf,
    /// What was drawn last: drawn again as it is while nothing changes.
    kept: Option<Kept>,
    letters: IdMap<Letters>,
    drawn: IdMap<Drawn>,
    /// Pictures being read, and what each object shows until then.
    reading: BTreeMap<String, Job<Texture>>,
    shown: BTreeMap<u32, String>,
    /// Something was drawn: from now on nothing is read in a frame.
    started: bool,
    errors: Vec<String>,
}

/// A finished drawing and what it was made from.
struct Kept {
    /// None: they had the stamp.
    made_of: Option<(UiComponents, UiLayout)>,
    stamp: Option<[u64; 2]>,
    widgets: WidgetRuntime,
    tints: BTreeMap<u32, [f32; 4]>,
    /// Matrices of the canvases in the world.
    worlds: Vec<Option<Mat4>>,
    screen: Arc<ScreenLayer>,
    /// Where the vertices of each batch begin.
    starts: Vec<u32>,
    /// Where each batch has something, and how many more places it may get
    /// before all is put together anew.
    regions: Vec<Region>,
    spare: Vec<usize>,
    sprites: Vec<SpriteBatch>,
}

impl Kept {
    fn shows(&self, scene: &CanvasScene, worlds: &[Option<Mat4>]) -> bool {
        // The ones that change most often first.
        self.widgets == *scene.widgets
            && self.worlds == worlds
            && self.stamp == scene.stamp
            && self.made_of.as_ref().is_none_or(|(components, layout)| {
                layout == scene.layout && components == scene.components
            })
    }
}

/// What the painter needs of a scene.
pub struct CanvasScene<'a> {
    pub components: &'a UiComponents,
    pub layout: &'a UiLayout,
    pub widgets: &'a WidgetRuntime,
    /// World matrix of a canvas object (world-space canvases).
    pub world: &'a dyn Fn(u32) -> Option<Mat4>,
    /// Numbers that change with the components and the layout
    /// ([`crate::Game::ui_stamp`]); None: they are compared.
    pub stamp: Option<[u64; 2]>,
    /// The elements that were changed or moved since these numbers were
    /// that ([`crate::Game::ui_touched`]); None: any may be another.
    pub touched: &'a dyn Fn([u64; 2]) -> Option<BTreeSet<u32>>,
}

impl CanvasPainter {
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Project folder the images are read from.
    pub fn set_root(&mut self, root: &Path) {
        if self.root != root {
            self.root = root.to_path_buf();
            self.fonts.set_root(root);
            self.images.clear();
            self.reading.clear();
            self.shown.clear();
            self.started = false;
            self.kept = None;
        }
    }

    /// The texture of a picture. Those of the first drawing are read at
    /// once; what scripts name later is read off the frame, and `None`
    /// until then.
    fn image(&mut self, renderer: &mut dyn TextureTaker, path: &str) -> Option<(u32, [u32; 2])> {
        if path.is_empty() {
            return None;
        }
        if let Some(known) = self.images.get(path) {
            return *known;
        }
        if self.reading.contains_key(path) {
            return None;
        }
        if self.images.len() + self.reading.len() >= MAX_IMAGES {
            self.images.insert(path.to_owned(), None);
            self.errors.push(format!(
                "the interface shows at most {MAX_IMAGES} pictures: {path} is left out"
            ));
            return None;
        }
        let (root, name) = (self.root.clone(), path.to_owned());
        let read = move || {
            let file = axiom_assets::resolve_file(&root, Path::new(&name))?;
            let bytes = std::fs::read(file).map_err(|error| Error(error.to_string()))?;
            axiom_assets::decode_texture(&bytes)
        };
        if self.started {
            self.reading.insert(path.to_owned(), Job::start(read));
            return None;
        }
        self.take_image(renderer, path.to_owned(), read());
        self.images[path]
    }

    fn take_image(&mut self, renderer: &mut dyn TextureTaker, path: String, read: Result<Texture>) {
        let loaded = read.and_then(|texture| {
            let handle = renderer.upload_effect_texture(&texture)?;
            Ok((handle, [texture.width, texture.height]))
        });
        if let Err(error) = &loaded {
            self.errors.push(format!("the picture {path}: {error}"));
        }
        self.images.insert(path, loaded.ok());
    }

    /// Take in pictures that were read. True: something looks different.
    fn poll_images(&mut self, renderer: &mut dyn TextureTaker) -> bool {
        let done: Vec<(String, Result<Texture>)> = self
            .reading
            .iter()
            .filter_map(|(path, job)| Some((path.clone(), job.take()?)))
            .collect();
        let changed = !done.is_empty();
        for (path, read) in done {
            self.reading.remove(&path);
            self.take_image(renderer, path, read);
        }
        changed
    }

    /// The picture of an object: while a new one is being read, the one
    /// before it.
    fn picture(
        &mut self,
        renderer: &mut dyn TextureTaker,
        node: u32,
        path: &str,
    ) -> Option<(u32, [u32; 2])> {
        let found = self.image(renderer, path);
        if self.reading.contains_key(path) {
            return *self.images.get(self.shown.get(&node)?)?;
        }
        if self.shown.get(&node).is_none_or(|shown| shown != path) {
            self.shown.insert(node, path.to_owned());
        }
        found
    }

    /// The character of an Input Field a point of the screen is at, for
    /// [`crate::Game::place_caret`].
    pub fn caret_at(
        &mut self,
        scene: &CanvasScene,
        request: &crate::ui_edit::CaretRequest,
    ) -> Option<usize> {
        let node = scene
            .components
            .input_fields
            .get(&request.node)?
            .text_component?;
        let text = scene.components.texts.get(&node)?;
        let rect = scene.layout.rects.get(&node)?;
        let mut canvases = scene.layout.canvases.iter();
        let canvas = canvases.find(|canvas| canvas.node == rect.canvas)?;
        if canvas.settings.render_mode == RenderMode::WorldSpace {
            return None;
        }
        let [ll, _, ur, ul] = rect
            .corners
            .map(|[x, y]| Vec2::new(x * canvas.scale, scene.layout.screen[1] - y * canvas.scale));
        let from = Vec2::from(request.point) - ul;
        let along = |side: Vec2, size: f32| from.dot(side) / side.length_squared().max(1e-6) * size;
        let point = [along(ur - ul, rect.size[0]), along(ll - ul, rect.size[1])];
        let content = scene.widgets.text_of(scene.components, node)?;
        let slot = self.fonts.slot(&text.font);
        let typed = typed_into(scene, node);
        let atlas = self.fonts.atlas(slot);
        let laid = lines_of(atlas.face(), rect.size, text, &content, typed);
        Some(laid.nearest(point))
    }

    /// Fonts and pictures that could not be read, since the last time.
    pub fn take_errors(&mut self) -> Vec<String> {
        let mut errors = std::mem::take(&mut self.errors);
        errors.extend(self.fonts.take_errors());
        errors
    }

    /// Forget GPU textures (a new renderer).
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        self.kept = None;
        self.fonts.unload(renderer);
        for (handle, _) in std::mem::take(&mut self.images).into_values().flatten() {
            let _ = renderer.unload_effect_texture(handle);
        }
    }

    /// Read the fonts and pictures of a scene and draw its letters, on a
    /// thread: its first frame then finds all of it on the card.
    pub fn read_ahead(&mut self, taker: &mut dyn TextureTaker, scene: &CanvasScene) -> Result<()> {
        if scene.layout.canvases.is_empty() {
            return Ok(());
        }
        self.paint_all(taker, scene, &BTreeSet::new())?;
        if self.fonts.settle() {
            self.drawn.clear();
            self.paint_all(taker, scene, &BTreeSet::new())?;
        }
        Ok(())
    }

    /// Queue the canvases on the renderer (screen layer and sprites).
    pub fn draw(&mut self, renderer: &mut Renderer3d, scene: &CanvasScene) -> Result<()> {
        if scene.layout.canvases.is_empty() {
            self.kept = None;
            return Ok(());
        }
        if self.fonts.poll() | self.poll_images(renderer) {
            self.kept = None;
            self.drawn.clear();
        }
        let worlds: Vec<Option<Mat4>> = scene
            .layout
            .canvases
            .iter()
            .filter(|canvas| canvas.settings.render_mode == RenderMode::WorldSpace)
            .map(|canvas| (scene.world)(canvas.node))
            .collect();
        if !self
            .kept
            .as_ref()
            .is_some_and(|kept| kept.shows(scene, &worlds))
        {
            let touched = self.touched(scene);
            if touched.is_none() {
                self.drawn.clear();
            }
            let touched = touched.unwrap_or_default();
            if !self.patch(renderer, scene, &worlds, &touched)? {
                let painted = self.paint_all(renderer, scene, &touched)?;
                let texts = match self.kept.take() {
                    Some(kept) if scene.stamp.is_some() => kept.widgets.texts,
                    _ => BTreeMap::new(),
                };
                let mut widgets = WidgetRuntime::default();
                widgets.texts = texts;
                self.kept = Some(Kept {
                    made_of: match scene.stamp {
                        Some(_) => None,
                        None => Some((scene.components.clone(), scene.layout.clone())),
                    },
                    stamp: scene.stamp,
                    widgets,
                    tints: painted.tints,
                    worlds,
                    screen: Arc::new(painted.screen),
                    starts: painted.starts,
                    spare: (painted.regions.iter())
                        .map(|own| own.len() + 1024)
                        .collect(),
                    regions: painted.regions,
                    sprites: painted.sprites,
                });
            }
            self.started = true;
            if let Some(kept) = &mut self.kept {
                kept.stamp = scene.stamp;
                let mut texts = std::mem::take(&mut kept.widgets.texts);
                texts.retain(|node, _| scene.widgets.texts.contains_key(node));
                for (node, text) in &scene.widgets.texts {
                    match texts.get_mut(node) {
                        Some(own) if own == text => {}
                        Some(own) => own.clone_from(text),
                        None => {
                            texts.insert(*node, text.clone());
                        }
                    }
                }
                kept.widgets = scene.widgets.without_texts();
                kept.widgets.texts = texts;
            }
        }
        if let Some(kept) = &self.kept {
            let frame = renderer.effects_mut();
            if kept.screen.draws() > 0 {
                frame.screen_layers.push(kept.screen.clone());
            }
            frame.sprites.extend(kept.sprites.iter().cloned());
        }
        Ok(())
    }

    /// The elements that may look different now; None: all of them.
    fn touched(&self, scene: &CanvasScene) -> Option<BTreeSet<u32>> {
        let kept = self.kept.as_ref()?;
        let (before, Some(_)) = (kept.stamp?, scene.stamp) else {
            return None;
        };
        let mut touched = (scene.touched)(before)?;
        // Those that show what is chosen or typed somewhere.
        touched.extend(scene.widgets.said(scene.components).special());
        let (old, new) = (&kept.widgets.texts, &scene.widgets.texts);
        touched.extend(old.keys().filter(|node| !new.contains_key(node)));
        let other = new
            .iter()
            .filter(|(node, text)| old.get(node) != Some(text));
        touched.extend(other.map(|(node, _)| *node));
        Some(touched)
    }

    /// Change what a few elements have in the last drawing. False: it has to
    /// be put together again.
    fn patch(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        worlds: &[Option<Mat4>],
        touched: &BTreeSet<u32>,
    ) -> Result<bool> {
        let Some(kept) = &mut self.kept else {
            return Ok(false);
        };
        let list = kept.widgets.open_dropdown.or(scene.widgets.open_dropdown);
        // Canvases in the world are few, and not kept this way.
        if list.is_some() || !worlds.is_empty() || self.drawn.is_empty() {
            return Ok(false);
        }
        let mut painter = Painter {
            tints: scene.widgets.tints(scene.components, scene.layout),
            ..Painter::default()
        };
        let mut nodes = touched.clone();
        let tints = [(&kept.tints, &painter.tints), (&painter.tints, &kept.tints)];
        for (one, other) in tints {
            let changed = one
                .iter()
                .filter(|(node, tint)| other.get(node) != Some(tint));
            nodes.extend(changed.map(|(node, _)| *node));
        }
        let starts = kept.starts.clone();
        let mut regions = std::mem::take(&mut kept.regions);
        // How many more places each may get before it is made anew.
        let mut spare = std::mem::take(&mut kept.spare);
        let said = scene.widgets.said(scene.components);
        let mut clips = BTreeMap::new();
        let mut masks = BTreeMap::new();
        let mut changes = Vec::new();
        for node in nodes {
            // What is not in the layout is not seen.
            let Some(rect) = scene.layout.rects.get(&node) else {
                continue;
            };
            let Some(canvas) = canvas_of(scene, rect) else {
                return Ok(false);
            };
            let clip = clip_in(scene, rect.parent, &mut clips);
            let frame = screen_frame(scene.layout, rect, canvas);
            let place = (&frame, Some(clip), canvas, false);
            self.paint_rect(renderer, scene, &said, &mut painter, rect, place);
            let mask = self.mask_of(renderer, scene, rect.parent, &mut masks);
            let mut pieces = painter.take_pieces(mask);
            let (Some(drawn), false) = (self.drawn.get_mut(&node), painter.full) else {
                return Ok(false);
            };
            let alike = |(old, new): (&Piece, &Piece)| {
                old.paint == new.paint
                    && old.mask == new.mask
                    && old.clip == new.clip
                    && old.vertices.len() == new.vertices.len()
            };
            let mut fits =
                drawn.pieces.len() == pieces.len() && drawn.pieces.iter().zip(&pieces).all(alike);
            for (old, new) in drawn.pieces.iter().zip(&mut pieces) {
                if !fits {
                    break;
                }
                new.placed = old.placed;
                let own = old.placed.batch as usize;
                fits = match seen(&new.vertices, new.clip) {
                    // One that was not seen has no place in a batch.
                    None => true,
                    Some(_) if old.placed.count == 0 => false,
                    Some(bounds) => {
                        let room = old.placed.room;
                        let stays = (0..2).all(|side| {
                            bounds[side] + 2.0 >= room[side]
                                && bounds[side + 2] - 2.0 <= room[side + 2]
                        });
                        // It may go anywhere as long as nothing that is drawn
                        // with something else is there.
                        let mut others = regions.iter_mut().enumerate();
                        let free = stays
                            || (spare[own] > 0
                                && !others.any(|(at, other)| at != own && other.meets(&bounds)));
                        if free && !stays {
                            regions[own].add(bounds);
                            spare[own] -= 1;
                            new.placed.room = bounds;
                        }
                        free
                    }
                };
            }
            if !fits {
                self.drawn.remove(&node);
                return Ok(false);
            }
            for (old, new) in drawn.pieces.iter().zip(&mut pieces) {
                if old.placed.count > 0 && old.vertices != new.vertices {
                    let from = starts[new.placed.batch as usize] + new.placed.first;
                    changes.push((from, new.vertices.clone()));
                }
            }
            drawn.pieces = pieces;
            drawn.tint = painter.tints.get(&node).copied().unwrap_or([1.0; 4]);
            (drawn.rect, drawn.clip, drawn.scale) = (*rect, clip, canvas);
            drawn.mask = mask;
        }
        self.fonts.upload(renderer)?;
        let Some(kept) = &mut self.kept else {
            return Ok(false);
        };
        if !changes.is_empty() {
            let Some(screen) = kept.screen.patched(changes) else {
                return Ok(false);
            };
            kept.screen = Arc::new(screen);
        }
        kept.tints = painter.tints;
        kept.regions = regions;
        kept.spare = spare;
        Ok(true)
    }

    /// Paint the canvases anew, in batches; elements that were not touched
    /// are taken as they were drawn, when they are where they were.
    fn paint_all(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        touched: &BTreeSet<u32>,
    ) -> Result<Painted> {
        let mut sprites = Vec::<SpriteBatch>::new();
        let mut painter = Painter::default();
        for attempt in 0..4 {
            painter = Painter {
                tints: scene.widgets.tints(scene.components, scene.layout),
                ..Painter::default()
            };
            self.paint(renderer, scene, &mut painter, touched);
            if !painter.full || attempt == 3 {
                break;
            }
            self.fonts.reset(painter.full_at);
            self.drawn.clear();
        }
        // Texts that are gone.
        self.letters
            .retain(|node, _| scene.layout.rects.contains_key(node));
        self.drawn
            .retain(|node, _| scene.layout.rects.contains_key(node));
        self.fonts.upload(renderer)?;
        let fonts = &self.fonts;
        let resolve = |texture: Option<u32>| match texture {
            Some(font @ LAST_ATLAS..=ATLAS) => fonts.handle((ATLAS - font) as usize),
            other => other,
        };
        let mut worlds = painter.worlds.iter().peekable();
        let (mut place, mut order) = (None, 0);
        for (at, triangle) in painter.triangles.iter().enumerate() {
            while let Some((_, own, sort)) = worlds.next_if(|own| own.0 <= at) {
                (place, order) = (Some(*own), *sort);
            }
            let texture = resolve(triangle.texture);
            let vertices = (0..3).map(|i| EffectVertex {
                position: triangle.points[i].to_array(),
                shape: axiom_render::effects::sprite::NO_MASK,
                color: triangle.color,
                uv: triangle.uv[i],
            });
            match sprites.last_mut() {
                Some(last) if last.texture == texture && last.place == place => {
                    last.vertices.extend(vertices)
                }
                _ => sprites.push(SpriteBatch {
                    place,
                    order,
                    texture,
                    blend: EffectBlend::Alpha,
                    vertices: vertices.collect(),
                    ..Default::default()
                }),
            }
        }
        let batches = std::mem::take(&mut painter.batches);
        let (batches, regions) = batches.finish(|slot| fonts.handle(slot as usize));
        let mut starts = Vec::with_capacity(batches.len());
        let mut start = 0;
        for batch in &batches {
            starts.push(start);
            start += batch.vertices.len() as u32;
        }
        Ok(Painted {
            tints: painter.tints,
            screen: ScreenLayer::new(&batches)?,
            starts,
            regions,
            sprites,
        })
    }

    fn paint(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        painter: &mut Painter,
        touched: &BTreeSet<u32>,
    ) {
        let layout = scene.layout;
        let said = scene.widgets.said(scene.components);
        let mut clips = BTreeMap::new();
        let mut masks = BTreeMap::new();
        let mut canvases: Vec<_> = layout.canvases.iter().collect();
        canvases.sort_by_key(|canvas| (canvas.settings.sort_order, canvas.node));
        for canvas in canvases {
            let world = canvas.settings.render_mode == RenderMode::WorldSpace;
            let root = layout.rects.get(&canvas.node);
            let matrix = if world {
                match (scene.world)(canvas.node) {
                    Some(matrix) => matrix,
                    None => continue,
                }
            } else {
                Mat4::IDENTITY
            };
            if world {
                let place = matrix.w_axis.truncate().to_array();
                let begin = painter.triangles.len();
                let order = canvas.settings.sort_order;
                painter.worlds.push((begin, place, order));
            }
            let root_size = root.map_or([0.0; 2], |rect| rect.size);
            // Canvas units to the world.
            let place = |point: [f32; 2]| -> Vec3 {
                matrix.transform_point3(Vec3::new(
                    point[0] - root_size[0] * 0.5,
                    point[1] - root_size[1] * 0.5,
                    0.0,
                ))
            };
            let mut rects: Vec<&UiRect> = layout
                .rects
                .values()
                .filter(|rect| rect.canvas == canvas.node)
                .collect();
            rects.sort_by_key(|rect| rect.depth);
            for rect in rects {
                if !world {
                    let clip = clip_in(scene, rect.parent, &mut clips);
                    let mask = self.mask_of(renderer, scene, rect.parent, &mut masks);
                    let tint = painter.tints.get(&rect.node).copied().unwrap_or([1.0; 4]);
                    let known = self.drawn.get(&rect.node).is_some_and(|drawn| {
                        drawn.rect == *rect
                            && drawn.clip == clip
                            && drawn.mask == mask
                            && drawn.tint == tint
                            && drawn.scale == canvas.scale
                    });
                    if !known || touched.contains(&rect.node) {
                        let frame = screen_frame(layout, rect, canvas.scale);
                        let place = (&frame, Some(clip), canvas.scale, false);
                        self.paint_rect(renderer, scene, &said, painter, rect, place);
                        let drawn = Drawn {
                            rect: *rect,
                            clip,
                            mask,
                            tint,
                            scale: canvas.scale,
                            pieces: painter.take_pieces(mask),
                        };
                        self.drawn.insert(rect.node, drawn);
                    }
                    if let Some(drawn) = self.drawn.get_mut(&rect.node) {
                        for piece in &mut drawn.pieces {
                            let batches = &mut painter.batches;
                            let own = (piece.paint, piece.mask);
                            piece.placed = batches.add(own, piece.clip, &piece.vertices);
                        }
                    }
                    continue;
                }
                // Lower left, lower right, upper right, upper left.
                let [ll, _, ur, ul] = rect.corners.map(place);
                let frame = Frame {
                    origin: ul,
                    right: ur - ul,
                    down: ll - ul,
                    size: rect.size,
                };
                let place = (&frame, None, canvas.scale, true);
                self.paint_rect(renderer, scene, &said, painter, rect, place);
            }
        }
        // An open dropdown's list over everything.
        if let Some(node) = scene.widgets.open_dropdown {
            self.paint_dropdown(scene, painter, node);
            for piece in painter.take_pieces(None) {
                let own = (piece.paint, piece.mask);
                painter.batches.add(own, piece.clip, &piece.vertices);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rect(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        said: &Said,
        painter: &mut Painter,
        rect: &UiRect,
        (frame, clip, scale, world): (&Frame, Option<[f32; 4]>, f32, bool),
    ) {
        let components = scene.components;
        let node = rect.node;
        if components
            .masks
            .get(&node)
            .is_some_and(|mask| !mask.show_mask_graphic)
        {
            return;
        }
        let tint = painter.tints.get(&node).copied().unwrap_or([1.0; 4]);
        let fade = |color: [f32; 4]| {
            let tinted = multiply(color, tint);
            [tinted[0], tinted[1], tinted[2], tinted[3] * rect.alpha]
        };
        // Shadows and outlines draw copies first: (offset, colour factor).
        let mut copies: Vec<([f32; 2], ShadowSettings)> = Vec::new();
        let more = |outline: bool| {
            components
                .more_shadows
                .iter()
                .filter(move |(id, kind, _)| *id == node && *kind == outline)
                .map(|(_, _, settings)| settings)
        };
        for shadow in components.shadows.get(&node).into_iter().chain(more(false)) {
            copies.push((shadow.effect_distance, *shadow));
        }
        for outline in components.outlines.get(&node).into_iter().chain(more(true)) {
            let [dx, dy] = outline.effect_distance;
            for offset in [[dx, dy], [dx, -dy], [-dx, dy], [-dx, -dy]] {
                copies.push((offset, *outline));
            }
        }
        let shifted = |frame: &Frame, offset: [f32; 2]| {
            // Canvas units: x right, y up.
            let unit_right = frame.right / frame.size[0].max(1e-6);
            let unit_down = frame.down / frame.size[1].max(1e-6);
            Frame {
                origin: frame.origin + unit_right * offset[0] - unit_down * offset[1],
                ..*frame
            }
        };
        let shadow_color = |effect: &ShadowSettings, color: [f32; 4]| {
            let mut out = effect.effect_color;
            if effect.use_graphic_alpha {
                out[3] *= color[3];
            }
            out[3] *= rect.alpha;
            out
        };
        if let Some(image) = components.images.get(&node) {
            let texture = self.picture(renderer, node, &image.sprite);
            if image.sprite.is_empty() || texture.is_some() {
                let color = fade(image.color);
                for (offset, effect) in &copies {
                    let copy = shifted(frame, *offset);
                    paint_image(
                        painter,
                        &copy,
                        image,
                        texture,
                        shadow_color(effect, color),
                        clip,
                    );
                }
                paint_image(painter, frame, image, texture, color, clip);
            }
        }
        if let Some(raw) = components.raw_images.get(&node) {
            let texture = self
                .picture(renderer, node, &raw.texture)
                .map(|(handle, _)| handle);
            if raw.texture.is_empty() || texture.is_some() {
                let [x, y, w, h] = raw.uv_rect;
                // Texture v runs down; the UV rectangle's y up.
                let uv = [[x, 1.0 - (y + h)], [x + w, 1.0 - y]];
                let color = fade(raw.color);
                for (offset, effect) in &copies {
                    let copy = shifted(frame, *offset);
                    painter.quad(
                        &copy,
                        [0.0, 0.0, copy.size[0], copy.size[1]],
                        uv,
                        shadow_color(effect, color),
                        texture,
                        clip,
                    );
                }
                painter.quad(
                    frame,
                    [0.0, 0.0, frame.size[0], frame.size[1]],
                    uv,
                    color,
                    texture,
                    clip,
                );
            }
        }
        if let Some(text) = components.texts.get(&node) {
            let content = said.get(node).unwrap_or_default();
            let typed = typed_into(scene, node);
            if !content.is_empty() || typed.is_some() {
                let color = fade(text.color);
                let slot = self.fonts.slot(&text.font);
                let atlas = (self.fonts.atlas(slot), slot as u32);
                let raster_scale = if world { 4.0 } else { scale };
                let known = self.letters.entry(node).or_default();
                let Some(()) =
                    known.follow(atlas, frame.size, text, (content, typed), raster_scale)
                else {
                    (painter.full, painter.full_at) = (true, slot);
                    return;
                };
                let atlas = ATLAS - slot as u32;
                for (offset, effect) in &copies {
                    let copy = shifted(frame, *offset);
                    let color = shadow_color(effect, color);
                    let typed = typed.map(|typed| typed.without_caret());
                    paint_text(painter, known, atlas, &copy, typed, (color, false), clip);
                }
                paint_text(painter, known, atlas, frame, typed, (color, true), clip);
            }
        }
    }

    /// The picture of the nearest Mask above, as it lies on the screen; one
    /// without a picture cuts by its rectangle alone ([`clip_in`]).
    fn mask_of(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        parent: Option<u32>,
        known: &mut BTreeMap<u32, Option<Mask>>,
    ) -> Option<Mask> {
        if scene.components.masks.is_empty() {
            return None;
        }
        let (mut way, mut found) = (Vec::new(), None);
        let mut current = parent;
        while let Some(id) = current {
            if let Some(own) = known.get(&id) {
                found = *own;
                break;
            }
            way.push(id);
            let rect = scene.layout.rects.get(&id)?;
            let image = scene.components.images.get(&id);
            let image = image.filter(|image| {
                scene.components.masks.contains_key(&id) && !image.sprite.is_empty()
            });
            if let Some((texture, pixels)) =
                image.and_then(|image| self.picture(renderer, id, &image.sprite))
            {
                let frame = screen_frame(scene.layout, rect, canvas_of(scene, rect)?);
                let whole = image.is_some_and(|image| image.preserve_aspect);
                let [x, y, w, h] = if whole {
                    fitted(rect.size, pixels)
                } else {
                    [0.0, 0.0, rect.size[0], rect.size[1]]
                };
                let [from, right, down] = [
                    frame.point(x, y),
                    frame.point(x + w, y),
                    frame.point(x, y + h),
                ]
                .map(Vec3::truncate);
                let place = Affine2::from_cols(right - from, down - from, from);
                found = (place.matrix2.determinant().abs() > 1e-6).then(|| Mask {
                    texture,
                    place: place.inverse(),
                });
                break;
            }
            current = rect.parent;
        }
        for id in way {
            known.insert(id, found);
        }
        found
    }

    /// The list has the look of its dropdown: the colour of its picture, and
    /// the font, size and colour of its caption.
    fn paint_dropdown(&mut self, scene: &CanvasScene, painter: &mut Painter, node: u32) {
        let components = scene.components;
        let Some(list) = scene.widgets.dropdown_list(components, scene.layout) else {
            return;
        };
        let Some(dropdown) = components.dropdowns.get(&node) else {
            return;
        };
        let value = scene.widgets.dropdowns.get(&node).copied();
        let value = value.unwrap_or(dropdown.value) as usize;
        let caption = dropdown.caption_text;
        let text = caption.and_then(|id| components.texts.get(&id));
        let text = TextSettings {
            alignment: crate::ui_widgets::TextAnchor::MiddleLeft,
            horizontal_overflow: HorizontalOverflow::Overflow,
            vertical_overflow: VerticalOverflow::Overflow,
            ..text.cloned().unwrap_or_default()
        };
        let [r, g, b, _] = text.color;
        let ink = [r, g, b, 1.0];
        let paper = components.images.get(&node).map(|image| image.color);
        let paper = match paper.filter(|color| color[3] >= 0.5) {
            Some([r, g, b, _]) => [r, g, b, 1.0],
            // It has none of its own: one the letters are seen on.
            None if r * 0.3 + g * 0.6 + b * 0.1 > 0.5 => [0.12, 0.12, 0.12, 1.0],
            None => [1.0; 4],
        };
        // Letters begin where those of the caption do.
        let left = |id: u32| Some(scene.layout.rects.get(&id)?.screen_bounds()?[0]);
        let own = caption.and_then(left).map(|at| at - list.frame[0]);
        let own = own.filter(|at| (0.0..list.frame[2] * 0.5).contains(at));
        let indent = own.unwrap_or(10.0 * list.scale);
        let frame = |rect: [f32; 4]| Frame {
            origin: Vec3::new(rect[0], rect[1], 0.0),
            right: Vec3::new(rect[2], 0.0, 0.0),
            down: Vec3::new(0.0, rect[3], 0.0),
            size: [rect[2] / list.scale, rect[3] / list.scale],
        };
        let everywhere = [0.0, 0.0, scene.layout.screen[0], scene.layout.screen[1]];
        let fill = |painter: &mut Painter, rect: [f32; 4], color: [f32; 4], clip: [f32; 4]| {
            let own = frame(rect);
            let whole = [0.0, 0.0, own.size[0], own.size[1]];
            painter.quad(&own, whole, [[0.0; 2]; 2], color, None, Some(clip));
        };
        let faint = |alpha: f32| [r, g, b, alpha];
        fill(painter, list.frame, paper, everywhere);
        fill(painter, list.frame, faint(0.5), everywhere);
        let inner = [
            list.frame[0] + 1.0,
            list.frame[1] + 1.0,
            (list.frame[2] - 2.0).max(0.0),
            (list.frame[3] - 2.0).max(0.0),
        ];
        fill(painter, inner, paper, everywhere);
        let slot = self.fonts.slot(&text.font);
        for (index, rect) in &list.items {
            if *index == value {
                fill(painter, *rect, faint(0.18), inner);
            }
            let label = dropdown.options.get(*index).map_or("", String::as_str);
            let room = [
                rect[0] + indent,
                rect[1],
                (rect[2] - indent).max(1.0),
                rect[3],
            ];
            let clip = intersect(Some(inner), *rect);
            let atlas = (self.fonts.atlas(slot), slot as u32);
            let own = frame(room);
            let mut letters = Letters::default();
            if letters
                .follow(atlas, own.size, &text, (label, None), list.scale)
                .is_none()
            {
                (painter.full, painter.full_at) = (true, slot);
                return;
            }
            let atlas = ATLAS - slot as u32;
            paint_text(
                painter,
                &letters,
                atlas,
                &own,
                None,
                (ink, true),
                Some(clip),
            );
        }
        if let Some(bar) = &list.bar {
            fill(painter, bar.track, faint(0.1), inner);
            fill(painter, bar.handle, faint(0.45), inner);
        }
    }
}

/// The largest rectangle with the sides of a picture inside of one.
fn fitted([w, h]: [f32; 2], pixels: [u32; 2]) -> [f32; 4] {
    let aspect = pixels[0] as f32 / pixels[1].max(1) as f32;
    let (fw, fh) = if w / h.max(1e-6) > aspect {
        (h * aspect, h)
    } else {
        (w, w / aspect.max(1e-6))
    };
    [(w - fw) / 2.0, (h - fh) / 2.0, fw, fh]
}

/// An Image by its type in a frame.
fn paint_image(
    painter: &mut Painter,
    frame: &Frame,
    image: &crate::ui_widgets::ImageSettings,
    texture: Option<(u32, [u32; 2])>,
    color: [f32; 4],
    clip: Option<[f32; 4]>,
) {
    let [w, h] = frame.size;
    let handle = texture.map(|(handle, _)| handle);
    let pixels = texture.map_or([1, 1], |(_, size)| size);
    let full = [[0.0, 0.0], [1.0, 1.0]];
    match image.image_type {
        ImageType::Simple => {
            let mut rect = [0.0, 0.0, w, h];
            if image.preserve_aspect && texture.is_some() {
                rect = fitted([w, h], pixels);
            }
            painter.quad(frame, rect, full, color, handle, clip);
        }
        ImageType::Sliced => {
            // Nine pieces: the border keeps its canvas size.
            let ppu = image.pixels_per_unit.max(0.01);
            let [left, right, top, bottom] = image.border;
            let px = [pixels[0] as f32, pixels[1] as f32];
            // Image pixels to canvas units (100 pixels per unit: one each).
            let unit = 100.0 / ppu;
            let (mut l, mut r, mut t, mut b) =
                (left * unit, right * unit, top * unit, bottom * unit);
            if l + r > w {
                let k = w / (l + r);
                l *= k;
                r *= k;
            }
            if t + b > h {
                let k = h / (t + b);
                t *= k;
                b *= k;
            }
            let xs = [0.0, l, w - r, w];
            let ys = [0.0, t, h - b, h];
            let us = [0.0, left / px[0], 1.0 - right / px[0], 1.0];
            let vs = [0.0, top / px[1], 1.0 - bottom / px[1], 1.0];
            for row in 0..3 {
                for column in 0..3 {
                    let rect = [
                        xs[column],
                        ys[row],
                        xs[column + 1] - xs[column],
                        ys[row + 1] - ys[row],
                    ];
                    if rect[2] > 0.0 && rect[3] > 0.0 {
                        painter.quad(
                            frame,
                            rect,
                            [[us[column], vs[row]], [us[column + 1], vs[row + 1]]],
                            color,
                            handle,
                            clip,
                        );
                    }
                }
            }
        }
        ImageType::Tiled => {
            let ppu = image.pixels_per_unit.max(0.01);
            let tile = [
                (pixels[0] as f32 * 100.0 / ppu).max(1.0),
                (pixels[1] as f32 * 100.0 / ppu).max(1.0),
            ];
            let columns = (w / tile[0]).ceil().min(64.0) as usize;
            let rows = (h / tile[1]).ceil().min(64.0) as usize;
            for row in 0..rows {
                for column in 0..columns {
                    let x = column as f32 * tile[0];
                    let y = row as f32 * tile[1];
                    let cw = (w - x).min(tile[0]);
                    let ch = (h - y).min(tile[1]);
                    painter.quad(
                        frame,
                        [x, y, cw, ch],
                        [[0.0, 0.0], [cw / tile[0], ch / tile[1]]],
                        color,
                        handle,
                        clip,
                    );
                }
            }
        }
        ImageType::Filled => {
            let amount = image.fill_amount.clamp(0.0, 1.0);
            match image.fill_method {
                FillMethod::Horizontal => {
                    let fw = w * amount;
                    let x = if image.fill_reverse { w - fw } else { 0.0 };
                    painter.quad(
                        frame,
                        [x, 0.0, fw, h],
                        [[x / w.max(1e-6), 0.0], [(x + fw) / w.max(1e-6), 1.0]],
                        color,
                        handle,
                        clip,
                    );
                }
                FillMethod::Vertical => {
                    let fh = h * amount;
                    // From the bottom up (reverse: from the top down).
                    let y = if image.fill_reverse { 0.0 } else { h - fh };
                    painter.quad(
                        frame,
                        [0.0, y, w, fh],
                        [[0.0, y / h.max(1e-6)], [1.0, (y + fh) / h.max(1e-6)]],
                        color,
                        handle,
                        clip,
                    );
                }
                FillMethod::Radial360 => {
                    // A fan from the centre, clockwise from its beginning, with
                    // a side at each corner of the rectangle on the way.
                    let centre = Vec2::new(w / 2.0, h / 2.0);
                    let at = |angle: f32| {
                        let direction = Vec2::new(angle.sin(), -angle.cos());
                        // To the rectangle's edge.
                        let reach = (centre.x / direction.x.abs().max(1e-6))
                            .min(centre.y / direction.y.abs().max(1e-6));
                        centre + direction * reach
                    };
                    let turn = std::f32::consts::TAU;
                    let begin = turn * 0.25 * f32::from(image.fill_origin as u8);
                    let sign = if image.fill_reverse { -1.0 } else { 1.0 };
                    let total = amount * turn;
                    let corner = w.atan2(h);
                    let half = turn * 0.5;
                    let corners = [corner, half - corner, half + corner, turn - corner];
                    let mut ways: Vec<f32> = corners
                        .map(|corner| (sign * (corner - begin)).rem_euclid(turn))
                        .into_iter()
                        .filter(|way| *way > 1e-4 && *way < total - 1e-4)
                        .collect();
                    ways.sort_by(f32::total_cmp);
                    ways.insert(0, 0.0);
                    ways.push(total);
                    // The two ends of a side are less than half a turn apart.
                    for pair in ways.windows(2).filter(|_| amount > 0.0) {
                        let (p0, p1) = (at(begin + sign * pair[0]), at(begin + sign * pair[1]));
                        let uv = |p: Vec2| [p.x / w.max(1e-6), p.y / h.max(1e-6)];
                        painter.triangle(
                            [centre, p0, p1].map(|at| frame.point(at.x, at.y)),
                            [uv(centre), uv(p0), uv(p1)],
                            color,
                            handle,
                            clip,
                        );
                    }
                }
            }
        }
    }
}

fn typed_into(scene: &CanvasScene, text: u32) -> Option<Typed> {
    let mut fields = scene.components.input_fields.iter();
    let (node, field) = fields.find(|(_, field)| field.text_component == Some(text))?;
    let caret = scene.widgets.caret().filter(|(focused, _)| focused == node);
    Some(Typed {
        multi_line: field.multi_line,
        caret: caret.map(|(_, caret)| {
            let chosen = caret.selection();
            (caret.at, chosen.start, chosen.end)
        }),
        off: caret.is_none_or(|(_, caret)| caret.off),
    })
}

/// A drawing of all canvases.
struct Painted {
    tints: BTreeMap<u32, [f32; 4]>,
    screen: ScreenLayer,
    starts: Vec<u32>,
    regions: Vec<Region>,
    sprites: Vec<SpriteBatch>,
}

/// The scale of the canvas of an element, when it is on the screen.
fn canvas_of(scene: &CanvasScene, rect: &UiRect) -> Option<f32> {
    let mut canvases = scene.layout.canvases.iter();
    let canvas = canvases.find(|canvas| canvas.node == rect.canvas)?;
    (canvas.settings.render_mode != RenderMode::WorldSpace).then_some(canvas.scale)
}

fn screen_frame(layout: &UiLayout, rect: &UiRect, scale: f32) -> Frame {
    // Lower left, lower right, upper right, upper left.
    let [ll, _, ur, ul] = rect
        .corners
        .map(|[x, y]| Vec3::new(x * scale, layout.screen[1] - y * scale, 0.0));
    Frame {
        origin: ul,
        right: ur - ul,
        down: ll - ul,
        size: rect.size,
    }
}

/// The screen rectangle what is in `parent` is clipped to by masks.
fn clip_in(
    scene: &CanvasScene,
    parent: Option<u32>,
    known: &mut BTreeMap<u32, [f32; 4]>,
) -> [f32; 4] {
    let [width, height] = scene.layout.screen;
    let whole = [0.0, 0.0, width, height];
    let components = scene.components;
    if components.masks.is_empty() && components.rect_masks.is_empty() {
        return whole;
    }
    // Up to where it is known, and down again.
    let mut way = Vec::new();
    let mut current = parent;
    let mut clip = whole;
    while let Some(id) = current {
        if let Some(own) = known.get(&id) {
            clip = *own;
            break;
        }
        way.push(id);
        current = scene.layout.rects.get(&id).and_then(|rect| rect.parent);
    }
    for id in way.into_iter().rev() {
        let rect = scene.layout.rects.get(&id);
        let bounds = rect.and_then(UiRect::screen_bounds);
        if let Some(mut bounds) = bounds.filter(|_| components.clips(id)) {
            if let Some(mask) = components.rect_masks.get(&id) {
                let canvas = rect.map(|rect| rect.canvas);
                let mut canvases = scene.layout.canvases.iter();
                let canvas = canvases.find(|own| Some(own.node) == canvas);
                let scale = canvas.map_or(1.0, |canvas| canvas.scale);
                let [left, bottom, right, top] = mask.padding.map(|v| v * scale);
                bounds = [
                    bounds[0] + left,
                    bounds[1] + top,
                    (bounds[2] - left - right).max(0.0),
                    (bounds[3] - top - bottom).max(0.0),
                ];
            }
            clip = intersect(Some(clip), bounds);
        }
        known.insert(id, clip);
    }
    clip
}

/// The letters of a text where they are in its rectangle, kept as long as
/// it says the same in the same shape.
#[derive(Default)]
struct Letters {
    made_of: Option<LettersOf>,
    laid: Lines,
    boxes: Vec<LetterBox>,
}

struct LettersOf {
    content: String,
    settings: TextSettings,
    size: [f32; 2],
    typed: Option<Typed>,
    scale: f32,
    /// The slot of the font, whether its file came, and how often its atlas
    /// was emptied.
    atlas: (u32, usize, u64),
}

impl Letters {
    /// None: the atlas is full.
    fn follow(
        &mut self,
        (atlas, slot): (&mut FontAtlas, u32),
        size: [f32; 2],
        text: &TextSettings,
        (content, typed): (&str, Option<Typed>),
        scale: f32,
    ) -> Option<()> {
        // The caret alone moves no letters, except in one long line.
        let typed = typed.map(|typed| Typed { off: true, ..typed });
        let face = std::ptr::from_ref(atlas.face()) as usize;
        let own = (slot, face, atlas.emptied);
        if self.made_of.as_ref().is_some_and(|of| {
            of.size == size
                && of.scale == scale
                && of.atlas == own
                && of.typed == typed
                && of.content == content
                && same_shape(&of.settings, text)
        }) {
            return Some(());
        }
        self.made_of = None;
        self.laid = lines_of(atlas.face(), size, text, content, typed);
        self.boxes.clear();
        for line in &self.laid.lines {
            let from = [line.x, self.laid.top + line.top + line.ascent];
            let letters = &self.laid.letters[line.letters.clone()];
            let boxes = atlas.letter_boxes(letters, &self.laid.styles, from, scale)?;
            self.boxes.extend(boxes);
        }
        self.made_of = Some(LettersOf {
            content: content.to_owned(),
            settings: TextSettings {
                text: String::new(),
                ..text.clone()
            },
            size,
            typed,
            scale,
            atlas: own,
        });
        Some(())
    }
}

fn paint_text(
    painter: &mut Painter,
    letters: &Letters,
    texture: u32,
    frame: &Frame,
    typed: Option<Typed>,
    (color, tags): ([f32; 4], bool),
    clip: Option<[f32; 4]>,
) {
    let laid = &letters.laid;
    let single = typed.is_some_and(|typed| !typed.multi_line);
    let width = frame.size[0];
    let none = [[0.0; 2]; 2];
    if let Some((_, start, end)) = typed.and_then(|typed| typed.caret) {
        for (index, line) in laid.lines.iter().enumerate() {
            let last = line.first + line.letters.len();
            let (from, to) = (start.max(line.first), end.min(last));
            if from >= to {
                continue;
            }
            let (left, right) = (laid.along(index, from), laid.along(index, to));
            let (left, right) = (left.max(0.0), right.min(width));
            let top = laid.top + line.top;
            painter.quad(
                frame,
                [left, top, right - left, line.height],
                none,
                [0.35, 0.6, 1.0, 0.45 * color[3]],
                None,
                clip,
            );
        }
    }
    // On the screen, neither turned nor stretched: letters are on whole
    // pixels, each pixel of the atlas on one of the screen.
    let unit = [
        frame.right.x / frame.size[0].max(1e-6),
        frame.down.y / frame.size[1].max(1e-6),
    ];
    let straight = clip.is_some()
        && frame.right.y.abs() + frame.down.x.abs() < 1e-3
        && letters.made_of.as_ref().is_some_and(|of| {
            unit.iter()
                .all(|unit| (unit - of.scale).abs() < of.scale * 1e-3)
        });
    for own in &letters.boxes {
        let rect = own.rect;
        // What is beyond a field is not seen.
        if single && (rect[0] < -1.0 || rect[0] + rect[2] > width + 1.0) {
            continue;
        }
        let style = laid.styles.get(usize::from(own.style));
        let color = match style.and_then(|style| style.color).filter(|_| tags) {
            Some([r, g, b, alpha]) => [r, g, b, alpha * color[3]],
            None => color,
        };
        if color[3] <= 0.0 {
            continue;
        }
        let corners = match own.pixels.filter(|_| straight) {
            Some([w, h]) => {
                let x = (frame.origin.x + rect[0] * unit[0]).round();
                let y = (frame.origin.y + rect[1] * unit[1]).round();
                let lean = own.lean * unit[1];
                [[x + lean, y], [x + w + lean, y], [x + w, y + h], [x, y + h]]
                    .map(|[x, y]| Vec3::new(x, y, 0.0))
            }
            None => {
                let [x, y, w, h] = rect;
                let lean = own.lean;
                [[x + lean, y], [x + w + lean, y], [x + w, y + h], [x, y + h]]
                    .map(|[x, y]| frame.point(x, y))
            }
        };
        painter.corners(corners, own.uv, color, Some(texture), clip);
    }
    let caret = typed.filter(|typed| !typed.off);
    if let Some((at, ..)) = caret.and_then(|typed| typed.caret) {
        let (line, x) = laid.place(at).unwrap_or((0, 0.0));
        let wide = (laid.font * 0.07).max(1.0);
        let own = laid.lines.get(line);
        let (y, high) = own.map_or((laid.top, laid.font), |own| {
            (laid.top + own.top, own.height)
        });
        painter.quad(
            frame,
            [x.clamp(0.0, (width - wide).max(0.0)), y, wide, high],
            none,
            color,
            None,
            clip,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thin_lines_cover_one_pixel_wherever_they_are() {
        let white = [1.0; 4];
        // The pixels whose middle is inside, of a line across or down.
        let covered = |at: f32, thick: f32, across: bool| {
            let frame = Frame {
                origin: Vec3::ZERO,
                right: Vec3::X * 100.0,
                down: Vec3::Y * 100.0,
                size: [100.0; 2],
            };
            let rect = match across {
                true => [10.0, at, 50.0, thick],
                false => [at, 10.0, thick, 50.0],
            };
            let mut painter = Painter::default();
            painter.quad(
                &frame,
                rect,
                [[0.0; 2]; 2],
                white,
                None,
                Some([0.0, 0.0, 100.0, 100.0]),
            );
            let corners = painter.vertices.iter();
            let sides: Vec<f32> = corners
                .map(|corner| corner.position[usize::from(across)])
                .collect();
            let low = sides.iter().copied().fold(f32::MAX, f32::min);
            let high = sides.iter().copied().fold(f32::MIN, f32::max);
            (0..100)
                .filter(|pixel| (low..high).contains(&(*pixel as f32 + 0.5)))
                .count()
        };
        for step in 0..40 {
            let at = 20.0 + step as f32 * 0.05;
            for across in [true, false] {
                // Two units at a scale of 0.42, and a hair.
                assert_eq!(covered(at, 0.84, across), 1, "{at} {across}");
                assert_eq!(covered(at, 0.05, across), 1, "{at} {across}");
                assert!((3..=4).contains(&covered(at, 3.4, across)), "{at} {across}");
                // Nothing stays nothing: an empty bar.
                assert_eq!(covered(at, 0.0, across), 0);
            }
        }
    }

    /// What a thread read and drew ahead is found by the first frame, in a
    /// renderer that began anew; letters that come later join the others.
    #[test]
    fn an_interface_drawn_ahead_looks_like_one_drawn_at_once() {
        use axiom_render::gpu3d::GpuContext;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-ahead-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("Red.ppm"),
            b"P6 2 2 255\n\xff\0\0\xff\0\0\xff\0\0\xff\0\0",
        )
        .unwrap();
        let rect = |y: f32| {
            serde_json::json!({"anchor_min": [0.5, 0.5], "anchor_max": [0.5, 0.5],
                "anchored_position": [0.0, y], "size_delta": [120.0, 40.0]})
        };
        let make = |text: &str| -> UiComponents {
            serde_json::from_value(serde_json::json!({
                "canvases": {"1": {}},
                "rect_transforms": {"2": rect(30.0), "3": rect(-30.0)},
                "texts": {"2": {"text": text, "font_size": 24.0}},
                "images": {"3": {"sprite": "Red.ppm"}},
            }))
            .unwrap()
        };
        let node = |node, parent| crate::ui::UiNode {
            node,
            parent,
            alive: true,
        };
        let nodes = [node(1, None), node(2, Some(1)), node(3, Some(1))];
        let widgets = WidgetRuntime::default();
        let format = axiom_render::gpu3d::wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let draw = |painter: &mut CanvasPainter, renderer: &mut Renderer3d, text: &str| {
            let components = make(text);
            let layout = crate::ui::layout(&components, &nodes, [160.0, 120.0]);
            let scene = CanvasScene {
                components: &components,
                layout: &layout,
                widgets: &widgets,
                world: &|_| None,
                stamp: None,
                touched: &|_| None,
            };
            renderer.effects_mut().clear();
            painter.draw(renderer, &scene).unwrap();
            let mut target = None;
            let camera = axiom_render::scene3d::Camera3d::default();
            renderer
                .render_to(&mut target, [160, 120], &[], &camera)
                .unwrap();
            context.read_pixels(target.unwrap().texture())
        };
        let mut plain = CanvasPainter::default();
        plain.set_root(&root);
        let want = draw(&mut plain, &mut renderer, "Hello");
        let red = want.chunks(4).filter(|p| p[0] > 200 && p[1] < 60).count();
        assert!(red > 3000, "the picture is there: {red}");
        let later = draw(&mut plain, &mut renderer, "World");
        assert_ne!(want, later);

        let mut uploader = renderer.uploader();
        let components = make("Hello");
        let layout = crate::ui::layout(&components, &nodes, [160.0, 120.0]);
        let (folder, texts) = (root.clone(), widgets.clone());
        let (mut ahead, held) = std::thread::spawn(move || {
            let mut painter = CanvasPainter::default();
            painter.set_root(&folder);
            let scene = CanvasScene {
                components: &components,
                layout: &layout,
                widgets: &texts,
                world: &|_| None,
                stamp: None,
                touched: &|_| None,
            };
            painter.read_ahead(&mut uploader, &scene).unwrap();
            (painter, uploader.take_effects())
        })
        .join()
        .unwrap();
        renderer.start_over().unwrap();
        renderer.adopt_effects(held);
        // Nothing has to be read any more.
        std::fs::remove_dir_all(&root).unwrap();
        assert!(draw(&mut ahead, &mut renderer, "Hello") == want);
        assert!(draw(&mut ahead, &mut renderer, "World") == later);
        assert_eq!(ahead.take_errors(), Vec::<String>::new());
    }

    /// Whatever is changed one after another, a painter that keeps what it
    /// drew shows the same as one that never drew before.
    #[test]
    fn what_is_kept_is_what_would_be_drawn() {
        use crate::ui_state::{Tracked, UiState};
        use axiom_render::gpu3d::{wgpu, GpuContext};
        use serde_json::json;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let place = |x: i32, y: i32, w: i32, h: i32| {
            json!({"anchor_min": [0, 1], "anchor_max": [0, 1], "pivot": [0, 1],
                "anchored_position": [x, -y], "size_delta": [w, h]})
        };
        // Cells of a picture and a text that lie over each other in part, a
        // button, a group, and a mask with a text that is larger.
        let mut value = json!({
            "canvases": {"1": {}},
            "rect_transforms": {"2": place(0, 0, 200, 150), "30": place(120, 10, 50, 30),
                "31": place(10, 100, 60, 20), "32": place(0, 0, 200, 40)},
            "images": {"30": {"color": [0.2, 0.5, 0.2, 1.0]}}, "texts": {
                "32": {"text": "behind the mask", "font_size": 20, "color": [1, 1, 0, 1]}},
            "canvas_groups": {"2": {}}, "buttons": {"30": {}}, "rect_masks": {"31": {}}
        });
        let mut nodes = vec![(1, None), (2, Some(1))];
        for at in 0..6 {
            let (image, text) = (10 + at * 2, 11 + at * 2);
            let color = [0.1 * at as f32, 0.2, 0.6, 0.8];
            value["rect_transforms"][image.to_string()] = place(at * 14 + 5, at * 9 + 5, 40, 24);
            value["rect_transforms"][text.to_string()] = place(4, 4, 34, 18);
            value["images"][image.to_string()] = json!({ "color": color });
            value["texts"][text.to_string()] = json!({"text": format!("{at}{at}"),
                "font_size": 14, "color": [1, 1, 1, 1], "horizontal_overflow": "overflow",
                "vertical_overflow": "overflow"});
            nodes.extend([(image as u32, Some(2)), (text as u32, Some(image as u32))]);
        }
        nodes.extend([(30, Some(1)), (31, Some(1)), (32, Some(31))]);
        let nodes: Vec<crate::ui::UiNode> = (nodes.into_iter())
            .map(|(node, parent)| crate::ui::UiNode {
                node,
                parent,
                alive: true,
            })
            .collect();
        let components: UiComponents = serde_json::from_value(value).unwrap();
        let mut widgets = WidgetRuntime::new(&components);
        let mut components = Tracked::from(components);
        let mut state = UiState::default();
        let mut layout = UiLayout::default();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut other = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut kept = CanvasPainter::default();
        let mut bytes = Vec::new();
        let hover = |widgets: &mut WidgetRuntime, layout: &UiLayout, ui: &Tracked, kind| {
            widgets.event(ui, layout, 30, &crate::events::EventData::new(kind));
        };
        for step in 0..16 {
            match step {
                1 => components.look_mut(15).texts.get_mut(&15).unwrap().text = "79".into(),
                2 => components.look_mut(16).images.get_mut(&16).unwrap().color = [1.0; 4],
                3 => components.look_mut(13).texts.get_mut(&13).unwrap().text = "long one".into(),
                4 => drop(widgets.texts.insert(17, "41".into())),
                5 => drop(widgets.texts.insert(17, "a script's".into())),
                6 => drop(widgets.texts.remove(&17)),
                7 => {
                    let rects = &mut components.place_mut(18).rect_transforms;
                    rects.get_mut(&18).unwrap().anchored_position = [90.0, -70.0];
                }
                8 => components.look_mut(18).images.get_mut(&18).unwrap().color = [0.0; 4],
                9 => components.look_mut(18).images.get_mut(&18).unwrap().color = [0.5; 4],
                10 => {
                    components
                        .place_mut(2)
                        .canvas_groups
                        .get_mut(&2)
                        .unwrap()
                        .alpha = 0.5
                }
                11 => hover(
                    &mut widgets,
                    &layout,
                    &components,
                    crate::events::EventKind::PointerEnter,
                ),
                12 => hover(
                    &mut widgets,
                    &layout,
                    &components,
                    crate::events::EventKind::PointerDown,
                ),
                13 => components.look_mut(32).texts.get_mut(&32).unwrap().text = "another".into(),
                14 => {
                    components
                        .look_mut(11)
                        .texts
                        .get_mut(&11)
                        .unwrap()
                        .font_size = 22.0
                }
                // Anything, nobody knows where.
                15 => components.texts.get_mut(&21).unwrap().text = "?".into(),
                _ => {}
            }
            state.see(&components, [0; 2], nodes.clone());
            state.lay_out(&components, &widgets, [200.0, 150.0], &mut layout);
            let stamp = state.stamp(&components);
            let shot = |painter: &mut CanvasPainter, renderer: &mut Renderer3d| {
                renderer.effects_mut().clear();
                let scene = CanvasScene {
                    components: &components,
                    layout: &layout,
                    widgets: &widgets,
                    world: &|_| None,
                    stamp: Some(stamp),
                    touched: &|since| {
                        let mut touched = components.touched(since[0])?;
                        touched.extend(state.moved(since[1])?);
                        Some(touched)
                    },
                };
                painter.draw(renderer, &scene).unwrap();
                let mut target = None;
                let camera = axiom_render::scene3d::Camera3d::default();
                renderer
                    .render_to(&mut target, [200, 150], &[], &camera)
                    .unwrap();
                let bytes = renderer.stats().screen_uploaded_bytes;
                (context.read_pixels(target.unwrap().texture()), bytes)
            };
            let (seen, uploaded) = shot(&mut kept, &mut renderer);
            bytes.push(uploaded);
            // At times the card has another drawing in between.
            let on = if step % 4 == 3 {
                &mut renderer
            } else {
                &mut other
            };
            let (fresh, _) = shot(&mut CanvasPainter::default(), on);
            let far = (seen.iter().zip(&fresh)).filter(|(a, b)| a.abs_diff(**b) > 0);
            let worst = far.clone().map(|(a, b)| a.abs_diff(*b)).max();
            // Letters are at other places of an atlas: rounding.
            assert!(
                worst.is_none_or(|worst| worst <= 1),
                "step {step}: {} by {worst:?}",
                far.count()
            );
        }
        // The two letters of a text, and not one more.
        let letters = 2 * 6 * std::mem::size_of::<ScreenVertex>();
        assert!(bytes[0] > letters * 8, "{bytes:?}");
        assert_eq!([bytes[1], bytes[2]], [letters, letters / 2], "{bytes:?}");
    }

    /// Under a Mask with a picture only what the picture covers is seen.
    #[test]
    fn masks_have_the_shape_of_their_picture() {
        use axiom_render::gpu3d::{wgpu, GpuContext};
        use serde_json::json;
        let Ok(context) = pollster::block_on(GpuContext::headless()) else {
            eprintln!("no GPU adapter; skipped");
            return;
        };
        let root = std::env::temp_dir().join(format!("axiom-mask-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        // Clear on the left, there on the right.
        let mut pixels = image_file(&[[0, 0, 0, 0], [255, 255, 255, 255]]);
        std::fs::write(root.join("half.gif"), std::mem::take(&mut pixels)).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let mut painter = CanvasPainter::default();
        painter.set_root(&root);
        let mut red = |sprite: &str, turned: f32| {
            let place = |size: f32| json!({"size_delta": [size, size]});
            let mut mask = place(100.0);
            mask["rotation"] = json!(turned);
            let components: UiComponents = serde_json::from_value(json!({
                "canvases": {"1": {}},
                "rect_transforms": {"2": mask, "3": place(60.0), "4": place(300.0)},
                "images": {"2": {"sprite": sprite}, "4": {"color": [1, 0, 0, 1]}},
                "masks": {"2": {"show_mask_graphic": false}}
            }))
            .unwrap();
            let nodes = [(1, None), (2, Some(1)), (3, Some(2)), (4, Some(3))];
            let nodes = nodes.map(|(node, parent)| crate::ui::UiNode {
                node,
                parent,
                alive: true,
            });
            let layout = crate::ui::layout(&components, &nodes, [200.0, 200.0]);
            let widgets = WidgetRuntime::new(&components);
            painter.started = false;
            renderer.effects_mut().clear();
            let scene = CanvasScene {
                components: &components,
                layout: &layout,
                widgets: &widgets,
                world: &|_| None,
                stamp: None,
                touched: &|_| None,
            };
            painter.draw(&mut renderer, &scene).unwrap();
            let mut target = None;
            let camera = axiom_render::scene3d::Camera3d::default();
            renderer
                .render_to(&mut target, [200, 200], &[], &camera)
                .unwrap();
            let pixels = context.read_pixels(target.unwrap().texture());
            [[60, 100], [140, 100], [100, 60], [100, 140], [170, 100]].map(|[x, y]| {
                let at = (y * 200 + x) * 4;
                pixels[at] > 200 && pixels[at + 1] < 60
            })
        };
        assert_eq!(red("", 0.0), [true, true, true, true, false]);
        assert_eq!(red("half.gif", 0.0)[..2], [false, true]);
        // Turned a quarter to the left the right half is above.
        assert_eq!(red("half.gif", 90.0)[2..], [true, false, false]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A picture one pixel high, as a file.
    fn image_file(pixels: &[[u8; 4]]) -> Vec<u8> {
        // PAM: a head in letters, then the pixels as they are.
        let head = format!(
            "P7\nWIDTH {}\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
            pixels.len()
        );
        let mut file = head.into_bytes();
        file.extend(pixels.iter().flatten());
        file
    }

    #[test]
    fn images_slice_fill_and_clip() {
        let frame = Frame {
            origin: Vec3::new(10.0, 10.0, 0.0),
            right: Vec3::new(100.0, 0.0, 0.0),
            down: Vec3::new(0.0, 50.0, 0.0),
            size: [100.0, 50.0],
        };
        let mut painter = Painter::default();
        let mut image = crate::ui_widgets::ImageSettings {
            image_type: ImageType::Sliced,
            border: [10.0, 10.0, 10.0, 10.0],
            ..Default::default()
        };
        paint_image(
            &mut painter,
            &frame,
            &image,
            Some((1, [40, 40])),
            [1.0; 4],
            None,
        );
        assert_eq!(painter.triangles.len(), 18, "nine pieces");
        // The top-left piece is 10 × 10 pixels.
        let corner = painter.triangles[0].points;
        assert_eq!(corner[1] - corner[0], Vec3::new(10.0, 0.0, 0.0));
        painter.triangles.clear();
        image.image_type = ImageType::Filled;
        image.fill_amount = 0.25;
        paint_image(&mut painter, &frame, &image, None, [1.0; 4], None);
        let right = painter.triangles[0].points[1];
        assert_eq!(right.x, 35.0, "a quarter of the width");
        painter.triangles.clear();
        // Round: a quarter of the area, of each beginning and way, and all of
        // it with the corners.
        use crate::ui_widgets::FillOrigin::{Bottom, Left, Right, Top};
        image.fill_method = FillMethod::Radial360;
        for origin in [Top, Right, Bottom, Left] {
            for (reverse, amount) in [(false, 0.25), (true, 0.25), (false, 0.6), (false, 1.0)] {
                painter.triangles.clear();
                image.fill_origin = origin;
                (image.fill_reverse, image.fill_amount) = (reverse, amount);
                paint_image(&mut painter, &frame, &image, None, [1.0; 4], None);
                let area = |own: &Triangle| {
                    let [a, b, c] = own.points;
                    (b - a).cross(c - a).length() * 0.5
                };
                let area: f32 = painter.triangles.iter().map(area).sum();
                if amount != 0.6 {
                    assert!((area - 5000.0 * amount).abs() < 0.5, "{origin:?} {area}");
                } else {
                    assert!((2000.0..4000.0).contains(&area));
                }
                // The first side leaves from the beginning.
                let first = painter.triangles[0].points[1] - Vec3::new(60.0, 35.0, 0.0);
                let wanted = match origin {
                    Top => Vec3::new(0.0, -25.0, 0.0),
                    Right => Vec3::new(50.0, 0.0, 0.0),
                    Bottom => Vec3::new(0.0, 25.0, 0.0),
                    Left => Vec3::new(-50.0, 0.0, 0.0),
                };
                assert!((first - wanted).length() < 0.01, "{origin:?} {first}");
            }
        }
        assert_eq!(
            intersect(Some([0.0, 0.0, 50.0, 50.0]), [25.0, 25.0, 50.0, 50.0]),
            [25.0, 25.0, 25.0, 25.0]
        );
    }
}
