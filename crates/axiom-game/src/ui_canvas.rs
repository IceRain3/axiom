//! Drawing Canvas (uGUI) objects: Images, Raw Images and Texts with their
//! Shadows and Outlines, clipped by Masks and Rect Mask 2Ds, tinted by
//! their controls' states, and an open Dropdown's list on top.
//! Screen-space canvases go on the renderer's screen layer (after
//! post-processing); world-space canvases are unlit sprites in the scene.
use crate::jobs::Job;
use crate::ui::{RenderMode, UiComponents, UiLayout, UiRect};
use crate::ui_render::{FontAtlas, Fonts};
use crate::ui_widgets::{
    FillMethod, HorizontalOverflow, ImageType, ShadowSettings, TextSettings, VerticalOverflow,
    WidgetRuntime,
};
use axiom_assets::Texture;
use axiom_core::{Error, Result};
use axiom_render::effects::{EffectBlend, EffectVertex, ScreenBatch, ScreenVertex, SpriteBatch};
use axiom_render::gpu3d::{Renderer3d, TextureTaker};
use glam::{Mat4, Vec2, Vec3};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    /// Screen clip [x, y, w, h] (screen-space canvases).
    clip: Option<[f32; 4]>,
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
    triangles: Vec<Triangle>,
    /// Where the triangles of each canvas in the world begin, where it is and
    /// its order.
    worlds: Vec<(usize, [f32; 3], i32)>,
    full: bool,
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
        if self.triangles.len() + 2 > MAX_TRIANGLES || color[3] <= 0.0 {
            return;
        }
        let [x, y, w, h] = rect;
        let [[u0, v0], [u1, v1]] = uv;
        let mut corners = [
            frame.point(x, y),
            frame.point(x + w, y),
            frame.point(x + w, y + h),
            frame.point(x, y + h),
        ];
        if clip.is_some() && w > 0.0 && h > 0.0 {
            keep_thin(&mut corners);
        }
        let [a, b, c, d] = corners;
        let triangle = |points: [Vec3; 3], uv: [[f32; 2]; 3]| Triangle {
            points,
            uv,
            color,
            texture,
            clip,
        };
        self.triangles
            .push(triangle([a, b, c], [[u0, v0], [u1, v0], [u1, v1]]));
        self.triangles
            .push(triangle([a, c, d], [[u0, v0], [u1, v1], [u0, v1]]));
    }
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
    parents: BTreeMap<u32, u32>,
    /// Matrices of the canvases in the world.
    worlds: Vec<Option<Mat4>>,
    screen: Vec<ScreenBatch>,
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
            && self.parents == *scene.parents
    }
}

/// What the painter needs of a scene.
pub struct CanvasScene<'a> {
    pub components: &'a UiComponents,
    pub layout: &'a UiLayout,
    pub widgets: &'a WidgetRuntime,
    /// Parent of each object.
    pub parents: &'a BTreeMap<u32, u32>,
    /// World matrix of a canvas object (world-space canvases).
    pub world: &'a dyn Fn(u32) -> Option<Mat4>,
    /// Numbers that change with the components and the layout
    /// ([`crate::Game::ui_stamp`]); None: they are compared.
    pub stamp: Option<[u64; 2]>,
}

impl CanvasPainter {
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
        let laid = lines_of(atlas, rect.size, text, &content, typed);
        Some(laid.nearest(atlas, point))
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
        self.paint_all(taker, scene)?;
        if self.fonts.settle() {
            self.paint_all(taker, scene)?;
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
            let (screen, sprites) = self.paint_all(renderer, scene)?;
            self.started = true;
            self.kept = Some(Kept {
                made_of: match scene.stamp {
                    Some(_) => None,
                    None => Some((scene.components.clone(), scene.layout.clone())),
                },
                stamp: scene.stamp,
                widgets: scene.widgets.clone(),
                parents: scene.parents.clone(),
                worlds,
                screen,
                sprites,
            });
        }
        if let Some(kept) = &self.kept {
            let frame = renderer.effects_mut();
            frame.screen.extend(kept.screen.iter().cloned());
            frame.sprites.extend(kept.sprites.iter().cloned());
        }
        Ok(())
    }

    /// Paint the canvases anew, in batches.
    fn paint_all(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
    ) -> Result<(Vec<ScreenBatch>, Vec<SpriteBatch>)> {
        let (mut screen, mut sprites) = (Vec::<ScreenBatch>::new(), Vec::<SpriteBatch>::new());
        let mut painter = Painter::default();
        for attempt in 0..2 {
            painter = Painter {
                tints: scene.widgets.tints(scene.components, scene.layout),
                ..Painter::default()
            };
            self.paint(renderer, scene, &mut painter);
            if !painter.full || attempt == 1 {
                break;
            }
            self.fonts.reset();
        }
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
            match triangle.clip {
                // Screen-space: screen vertices, batched by texture and clip.
                Some(clip) => {
                    let clip = [
                        clip[0].max(0.0) as u32,
                        clip[1].max(0.0) as u32,
                        clip[2].max(0.0).ceil() as u32,
                        clip[3].max(0.0).ceil() as u32,
                    ];
                    let vertices = (0..3).map(|i| ScreenVertex {
                        position: [triangle.points[i].x, triangle.points[i].y],
                        uv: triangle.uv[i],
                        color: triangle.color,
                    });
                    match screen.last_mut() {
                        Some(last) if last.texture == texture && last.clip == Some(clip) => {
                            last.vertices.extend(vertices)
                        }
                        _ => screen.push(ScreenBatch {
                            texture,
                            clip: Some(clip),
                            vertices: vertices.collect(),
                        }),
                    }
                }
                None => {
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
            }
        }
        Ok((screen, sprites))
    }

    fn paint(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        painter: &mut Painter,
    ) {
        let layout = scene.layout;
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
            // Canvas units to drawing space.
            let place = |point: [f32; 2]| -> Vec3 {
                if world {
                    matrix.transform_point3(Vec3::new(
                        point[0] - root_size[0] * 0.5,
                        point[1] - root_size[1] * 0.5,
                        0.0,
                    ))
                } else {
                    Vec3::new(
                        point[0] * canvas.scale,
                        layout.screen[1] - point[1] * canvas.scale,
                        0.0,
                    )
                }
            };
            let mut rects: Vec<&UiRect> = layout
                .rects
                .values()
                .filter(|rect| rect.canvas == canvas.node)
                .collect();
            rects.sort_by_key(|rect| rect.depth);
            for rect in rects {
                // Lower left, lower right, upper right, upper left.
                let [ll, _, ur, ul] = rect.corners.map(place);
                let frame = Frame {
                    origin: ul,
                    right: ur - ul,
                    down: ll - ul,
                    size: rect.size,
                };
                let clip = if world {
                    None
                } else {
                    Some(self.clip(scene, rect.node))
                };
                self.paint_rect(
                    renderer,
                    scene,
                    painter,
                    rect,
                    &frame,
                    clip,
                    canvas.scale,
                    world,
                );
            }
        }
        // An open dropdown's list over everything.
        if let Some(node) = scene.widgets.open_dropdown {
            self.paint_dropdown(scene, painter, node);
        }
    }

    /// The screen rectangle a node is clipped to by masks above it.
    fn clip(&self, scene: &CanvasScene, node: u32) -> [f32; 4] {
        let mut clip = None;
        let mut current = scene.parents.get(&node).copied();
        let mut steps = 0;
        while let Some(id) = current {
            let masked = scene.components.masks.contains_key(&id)
                || scene.components.rect_masks.contains_key(&id);
            if masked {
                if let Some(mut bounds) =
                    scene.layout.rects.get(&id).and_then(UiRect::screen_bounds)
                {
                    if let Some(mask) = scene.components.rect_masks.get(&id) {
                        let scale = scene
                            .layout
                            .canvases
                            .iter()
                            .find(|canvas| {
                                Some(canvas.node) == scene.layout.rects.get(&id).map(|r| r.canvas)
                            })
                            .map_or(1.0, |canvas| canvas.scale);
                        let [left, bottom, right, top] = mask.padding.map(|v| v * scale);
                        bounds = [
                            bounds[0] + left,
                            bounds[1] + top,
                            (bounds[2] - left - right).max(0.0),
                            (bounds[3] - top - bottom).max(0.0),
                        ];
                    }
                    clip = Some(intersect(clip, bounds));
                }
            }
            steps += 1;
            if steps > 64 {
                break;
            }
            current = scene.parents.get(&id).copied();
        }
        clip.unwrap_or([0.0, 0.0, scene.layout.screen[0], scene.layout.screen[1]])
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_rect(
        &mut self,
        renderer: &mut dyn TextureTaker,
        scene: &CanvasScene,
        painter: &mut Painter,
        rect: &UiRect,
        frame: &Frame,
        clip: Option<[f32; 4]>,
        scale: f32,
        world: bool,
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
            let content = scene
                .widgets
                .text_of(components, node)
                .unwrap_or_else(|| text.text.clone());
            if !content.is_empty() || typed_into(scene, node).is_some() {
                let color = fade(text.color);
                let slot = self.fonts.slot(&text.font);
                let atlas = (self.fonts.atlas(slot), ATLAS - slot as u32);
                let typed = typed_into(scene, node);
                let raster_scale = if world { 4.0 } else { scale };
                for (offset, effect) in &copies {
                    let copy = shifted(frame, *offset);
                    paint_text(
                        painter,
                        (&mut *atlas.0, atlas.1),
                        &copy,
                        text,
                        (&content, typed.map(|typed| typed.without_caret())),
                        shadow_color(effect, color),
                        clip,
                        raster_scale,
                    );
                }
                paint_text(
                    painter,
                    atlas,
                    frame,
                    text,
                    (&content, typed),
                    color,
                    clip,
                    raster_scale,
                );
            }
        }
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
            let atlas = (self.fonts.atlas(slot), ATLAS - slot as u32);
            let own = frame(room);
            paint_text(
                painter,
                atlas,
                &own,
                &text,
                (label, None),
                ink,
                Some(clip),
                list.scale,
            );
        }
        if let Some(bar) = &list.bar {
            fill(painter, bar.track, faint(0.1), inner);
            fill(painter, bar.handle, faint(0.45), inner);
        }
    }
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
                let aspect = pixels[0] as f32 / pixels[1].max(1) as f32;
                let (fw, fh) = if w / h.max(1e-6) > aspect {
                    (h * aspect, h)
                } else {
                    (w, w / aspect.max(1e-6))
                };
                rect = [(w - fw) / 2.0, (h - fh) / 2.0, fw, fh];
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
                    // A fan from the centre, clockwise from the top.
                    let steps = (amount * 64.0).ceil().max(1.0) as usize;
                    let centre = Vec2::new(w / 2.0, h / 2.0);
                    let at = |angle: f32| {
                        let direction = Vec2::new(angle.sin(), -angle.cos());
                        // To the rectangle's edge.
                        let reach = (centre.x / direction.x.abs().max(1e-6))
                            .min(centre.y / direction.y.abs().max(1e-6));
                        centre + direction * reach
                    };
                    let sign = if image.fill_reverse { -1.0 } else { 1.0 };
                    let total = amount * std::f32::consts::TAU;
                    for step in 0..steps {
                        if painter.triangles.len() + 1 > MAX_TRIANGLES {
                            break;
                        }
                        let a0 = sign * total * step as f32 / steps as f32;
                        let a1 = sign * total * (step + 1) as f32 / steps as f32;
                        let (p0, p1) = (at(a0), at(a1));
                        let uv = |p: Vec2| [p.x / w.max(1e-6), p.y / h.max(1e-6)];
                        painter.triangles.push(Triangle {
                            points: [
                                frame.point(centre.x, centre.y),
                                frame.point(p0.x, p0.y),
                                frame.point(p1.x, p1.y),
                            ],
                            uv: [uv(centre), uv(p0), uv(p1)],
                            color,
                            texture: handle,
                            clip,
                        });
                    }
                }
            }
        }
    }
}

/// Lines of text within a width (wrapping on spaces when allowed).
fn wrap(atlas: &FontAtlas, text: &str, size: f32, width: Option<f32>) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let Some(width) = width else {
            lines.push(paragraph.to_owned());
            continue;
        };
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if !line.is_empty() && atlas.measure(&candidate, size)[0] > width {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = candidate;
            }
        }
        lines.push(line);
    }
    lines
}

/// The font size and lines a Text uses in its rectangle.
pub(crate) fn fit_text(
    atlas: &FontAtlas,
    text: &TextSettings,
    content: &str,
    size: [f32; 2],
) -> (f32, Vec<String>) {
    let width = (text.horizontal_overflow == HorizontalOverflow::Wrap).then_some(size[0]);
    let lay = |font: f32| {
        let lines = wrap(atlas, content, font, width);
        let height = atlas.measure("Ag", font)[1] * text.line_spacing * lines.len() as f32;
        let widest = lines
            .iter()
            .map(|line| atlas.measure(line, font)[0])
            .fold(0.0, f32::max);
        (lines, height, widest)
    };
    if text.best_fit {
        let mut font = text.max_size.floor();
        while font > text.min_size {
            let (lines, height, widest) = lay(font);
            if height <= size[1] && widest <= size[0] {
                return (font, lines);
            }
            font -= 1.0;
        }
        let font = text.min_size;
        return (font, lay(font).0);
    }
    (text.font_size, lay(text.font_size).0)
}

/// The Input Field a Text shows, as far as drawing it goes.
#[derive(Clone, Copy)]
struct Typed {
    multi_line: bool,
    /// The caret and the selection, while it is typed into.
    caret: Option<(usize, usize, usize)>,
    off: bool,
}

impl Typed {
    fn without_caret(self) -> Self {
        Self {
            off: true,
            caret: self.caret.map(|(at, ..)| (at, at, at)),
            ..self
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

/// The lines of a text where they are in its rectangle.
struct Lines {
    font: f32,
    height: f32,
    top: f32,
    /// The first character of each line, the line and its left end.
    lines: Vec<(usize, String, f32)>,
}

impl Lines {
    /// The line a character place is on, and how far along it.
    fn place(&self, atlas: &FontAtlas, at: usize) -> Option<(usize, f32)> {
        let line = self.lines.iter().rposition(|(first, ..)| *first <= at)?;
        let (first, text, x) = &self.lines[line];
        let before: String = text.chars().take(at - first).collect();
        Some((line, x + atlas.measure(&before, self.font)[0]))
    }

    /// The character place nearest to a point.
    fn nearest(&self, atlas: &FontAtlas, [x, y]: [f32; 2]) -> usize {
        let line = ((y - self.top) / self.height.max(1e-4)).floor().max(0.0) as usize;
        let Some((first, text, left)) = self.lines.get(line.min(self.lines.len().max(1) - 1))
        else {
            return 0;
        };
        let (mut before, mut place) = (String::new(), *left);
        for (index, letter) in text.chars().enumerate() {
            before.push(letter);
            let next = left + atlas.measure(&before, self.font)[0];
            if x < (place + next) * 0.5 {
                return first + index;
            }
            place = next;
        }
        first + text.chars().count()
    }
}

fn lines_of(
    atlas: &FontAtlas,
    [w, h]: [f32; 2],
    text: &TextSettings,
    content: &str,
    typed: Option<Typed>,
) -> Lines {
    // One line that is typed into goes on beyond the rectangle.
    let single = typed.is_some_and(|typed| !typed.multi_line);
    let (font, lines) = if single {
        let font = if text.best_fit {
            text.max_size.min(h.max(text.min_size))
        } else {
            text.font_size
        };
        (font, vec![content.to_owned()])
    } else {
        fit_text(atlas, text, content, [w, h])
    };
    let height = atlas.measure("Ag", font)[1] * text.line_spacing;
    let mut first = 0;
    let mut placed: Vec<(usize, String, f32)> = Vec::with_capacity(lines.len());
    let (horizontal, vertical) = text.alignment.split();
    for line in lines {
        let width = atlas.measure(&line, font)[0];
        let mut x = match horizontal {
            1 => (w - width) / 2.0,
            2 => w - width,
            _ => 0.0,
        };
        if single && width > w {
            // The end shows; while it is typed into, the caret does.
            let at = typed.and_then(|typed| typed.caret).map(|(at, ..)| at);
            let before: String = line.chars().take(at.unwrap_or(0)).collect();
            let caret = atlas.measure(&before, font)[0];
            x = (w - 1.0 - caret).min(0.0);
        }
        let count = line.chars().count();
        placed.push((first, line, x));
        // The space or the line break it was cut at.
        first += count + 1;
    }
    if text.vertical_overflow == VerticalOverflow::Truncate && !single {
        let fits = ((h + 0.01) / height.max(1e-4)).floor().max(0.0) as usize;
        // The line with the caret stays in sight.
        let at = typed.and_then(|typed| typed.caret).map_or(0, |(at, ..)| at);
        let line = placed.iter().rposition(|(first, ..)| *first <= at);
        let skip = line.map_or(0, |line| (line + 1).saturating_sub(fits.max(1)));
        placed.drain(..skip);
        placed.truncate(fits);
    }
    let total = height * placed.len() as f32;
    Lines {
        font,
        height,
        top: match vertical {
            1 => (h - total) / 2.0,
            2 => h - total,
            _ => 0.0,
        },
        lines: placed,
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_text(
    painter: &mut Painter,
    (atlas, texture): (&mut FontAtlas, u32),
    frame: &Frame,
    text: &TextSettings,
    (content, typed): (&str, Option<Typed>),
    color: [f32; 4],
    clip: Option<[f32; 4]>,
    raster_scale: f32,
) {
    let laid = lines_of(atlas, frame.size, text, content, typed);
    let single = typed.is_some_and(|typed| !typed.multi_line);
    let width = frame.size[0];
    let none = [[0.0; 2]; 2];
    if let Some((_, start, end)) = typed.and_then(|typed| typed.caret) {
        for (index, (first, line, _)) in laid.lines.iter().enumerate() {
            let last = first + line.chars().count();
            let (from, to) = (start.max(*first), end.min(last));
            if from >= to {
                continue;
            }
            let edge = |at: usize| laid.place(atlas, at).map_or(0.0, |(_, x)| x);
            // Of the place after the last letter only this line knows.
            let before: String = line.chars().take(to - first).collect();
            let right = laid.lines[index].2 + atlas.measure(&before, laid.font)[0];
            let (left, right) = (edge(from).max(0.0), right.min(width));
            let top = laid.top + laid.height * index as f32;
            painter.quad(
                frame,
                [left, top, right - left, laid.height],
                none,
                [0.35, 0.6, 1.0, 0.45 * color[3]],
                None,
                clip,
            );
        }
    }
    let raster = (laid.font * raster_scale).clamp(6.0, 128.0);
    for (index, (_, line, x)) in laid.lines.iter().enumerate() {
        let y = laid.top + laid.height * index as f32;
        match atlas.glyph_boxes(line, [*x, y], laid.font, raster, false) {
            Some(boxes) => {
                for (rect, uv) in boxes {
                    // What is beyond a field is not seen.
                    if single && (rect[0] < -1.0 || rect[0] + rect[2] > width + 1.0) {
                        continue;
                    }
                    painter.quad(frame, rect, uv, color, Some(texture), clip);
                }
            }
            None => painter.full = true,
        }
    }
    let caret = typed.filter(|typed| !typed.off);
    if let Some((at, ..)) = caret.and_then(|typed| typed.caret) {
        let (line, x) = laid.place(atlas, at).unwrap_or((0, 0.0));
        let wide = (laid.font * 0.07).max(1.0);
        let y = laid.top + laid.height * line as f32;
        painter.quad(
            frame,
            [x.clamp(0.0, (width - wide).max(0.0)), y, wide, laid.height],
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
    use crate::ui_widgets::TextAnchor;

    #[test]
    fn texts_fit_wrap_and_truncate() {
        let atlas = FontAtlas::new();
        let mut text = TextSettings {
            font_size: 20.0,
            ..Default::default()
        };
        let (_, lines) = fit_text(&atlas, &text, "one two three four five", [80.0, 200.0]);
        assert!(lines.len() >= 3, "{lines:?}");
        text.horizontal_overflow = HorizontalOverflow::Overflow;
        assert_eq!(
            fit_text(&atlas, &text, "one two three", [10.0, 200.0])
                .1
                .len(),
            1
        );
        text.best_fit = true;
        text.max_size = 60.0;
        text.min_size = 8.0;
        let (font, _) = fit_text(&atlas, &text, "Hello", [60.0, 100.0]);
        assert!((8.0..60.0).contains(&font), "{font}");
        assert_eq!(TextAnchor::LowerRight.split(), (2, 2));
        assert_eq!(TextAnchor::MiddleCenter.split(), (1, 1));
    }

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
            let corners = painter
                .triangles
                .iter()
                .flat_map(|triangle| triangle.points);
            let sides: Vec<f32> = corners
                .map(|point| if across { point.y } else { point.x })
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
        let parents = BTreeMap::from([(2, 1), (3, 1)]);
        let format = axiom_render::gpu3d::wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = pollster::block_on(Renderer3d::offscreen(&context, format)).unwrap();
        let draw = |painter: &mut CanvasPainter, renderer: &mut Renderer3d, text: &str| {
            let components = make(text);
            let layout = crate::ui::layout(&components, &nodes, [160.0, 120.0]);
            let scene = CanvasScene {
                components: &components,
                layout: &layout,
                widgets: &widgets,
                parents: &parents,
                world: &|_| None,
                stamp: None,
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
        let (folder, others, texts) = (root.clone(), parents.clone(), widgets.clone());
        let (mut ahead, held) = std::thread::spawn(move || {
            let mut painter = CanvasPainter::default();
            painter.set_root(&folder);
            let scene = CanvasScene {
                components: &components,
                layout: &layout,
                widgets: &texts,
                parents: &others,
                world: &|_| None,
                stamp: None,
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
        image.fill_method = FillMethod::Radial360;
        paint_image(&mut painter, &frame, &image, None, [1.0; 4], None);
        assert_eq!(painter.triangles.len(), 16);
        assert_eq!(
            intersect(Some([0.0, 0.0, 50.0, 50.0]), [25.0, 25.0, 50.0, 50.0]),
            [25.0, 25.0, 25.0, 25.0]
        );
    }
}
