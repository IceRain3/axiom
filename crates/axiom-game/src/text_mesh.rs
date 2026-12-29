//! Drawing Text Meshes: texts in the scene, on their objects' XY planes,
//! unlit. Glyphs are laid out when a text changes, not every frame. Hosts
//! keep one [`TextMeshPainter`] per renderer.
use crate::effects::{TextMeshSettings, MAX_TEXT_MESHES};
use crate::ui_render::{FontAtlas, Fonts, GlyphBox};
use axiom_core::Result;
use axiom_render::effects::{sprite, EffectBlend, EffectVertex, SpriteBatch};
use axiom_render::gpu3d::Renderer3d;
use glam::{Mat4, Vec3};
use std::collections::BTreeMap;

/// Height of a line while laying out; scaled to the text's size after.
const EM: f32 = 100.0;
/// Glyph sizes in the atlas, smaller when the bigger ones do not fit.
const RASTERS: [f32; 3] = [96.0, 48.0, 24.0];

/// A text's glyphs in its object's units (x, top y, width, height; y up).
struct Laid {
    settings: TextMeshSettings,
    glyphs: Vec<GlyphBox>,
    /// The triangles, for an object at `world`: kept while it stays there.
    world: Mat4,
    vertices: Vec<EffectVertex>,
}

impl Laid {
    fn shows(&self, settings: &TextMeshSettings, text: &str) -> bool {
        // Everything but the text itself, which a script may have changed.
        let TextMeshSettings {
            text: _,
            font,
            size,
            color,
            alignment,
            line_spacing,
            order_in_layer: _,
        } = settings;
        self.settings.text == text
            && self.settings.font == *font
            && self.settings.size == *size
            && self.settings.color == *color
            && self.settings.alignment == *alignment
            && self.settings.line_spacing == *line_spacing
    }

    fn place(&mut self, world: Mat4) {
        if self.world == world {
            return;
        }
        self.world = world;
        self.vertices.clear();
        self.vertices.reserve(self.glyphs.len() * 6);
        for ([x, y, w, h], [[u0, v0], [u1, v1]]) in &self.glyphs {
            let corner = |x: f32, y: f32, uv: [f32; 2]| EffectVertex {
                position: world.transform_point3(Vec3::new(x, y, 0.0)).to_array(),
                shape: sprite::NO_MASK,
                color: self.settings.color,
                uv,
            };
            let a = corner(*x, y - h, [*u0, *v1]);
            let b = corner(x + w, y - h, [*u1, *v1]);
            let c = corner(x + w, *y, [*u1, *v0]);
            let d = corner(*x, *y, [*u0, *v0]);
            self.vertices.extend([a, b, c, a, c, d]);
        }
    }
}

#[derive(Default)]
pub struct TextMeshPainter {
    fonts: Fonts,
    raster: usize,
    laid: BTreeMap<u32, Laid>,
}

/// Glyph quads of a text; None when the atlas is full.
fn lay_out(atlas: &mut FontAtlas, text: &TextMeshSettings, raster: f32) -> Option<Vec<GlyphBox>> {
    let line_height = atlas.measure("Ag", EM)[1] * text.line_spacing;
    let lines: Vec<&str> = text.text.lines().collect();
    let (horizontal, vertical) = text.alignment.split();
    let shift = |place: u8, length: f32| -length * f32::from(place) / 2.0;
    let top = shift(vertical, line_height * lines.len() as f32);
    let scale = text.size / EM;
    let mut glyphs = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let left = shift(horizontal, atlas.measure(line, EM)[0]);
        let origin = [left, top + line_height * index as f32];
        let boxes = atlas.glyph_boxes(line, origin, EM, raster, false)?;
        glyphs.extend(
            boxes
                .into_iter()
                .map(|([x, y, w, h], uv)| ([x * scale, -y * scale, w * scale, h * scale], uv)),
        );
    }
    Some(glyphs)
}

impl TextMeshPainter {
    /// Project folder the fonts are read from.
    pub fn set_root(&mut self, root: &std::path::Path) {
        self.fonts.set_root(root);
    }

    /// Fonts that could not be read, since the last time.
    pub fn take_errors(&mut self) -> Vec<String> {
        self.fonts.take_errors()
    }

    /// Lay out the texts that changed and turn them into triangles where
    /// their objects are. `world` gives the objects' matrices (objects it
    /// does not know are skipped), `live` the texts scripts changed.
    fn lay<'s>(
        &mut self,
        texts: &BTreeMap<u32, TextMeshSettings>,
        world: impl Fn(u32) -> Option<Mat4>,
        live: impl Fn(u32) -> Option<&'s str>,
    ) {
        let shown: BTreeMap<u32, (&TextMeshSettings, &str, Mat4)> = texts
            .iter()
            .filter_map(|(&id, settings)| {
                let text = live(id).unwrap_or(&settings.text);
                Some((id, (settings, text, world(id)?)))
            })
            .take(MAX_TEXT_MESHES)
            .collect();
        self.laid.retain(|id, _| shown.contains_key(id));
        if self.fonts.poll() {
            self.laid.clear();
        }
        // Larger atlases first, then smaller letters.
        for _ in 0..RASTERS.len() + 2 {
            let mut full = None;
            for (&id, &(settings, text, _)) in &shown {
                if self
                    .laid
                    .get(&id)
                    .is_some_and(|laid| laid.shows(settings, text))
                {
                    continue;
                }
                let settings = TextMeshSettings {
                    text: text.to_owned(),
                    ..settings.clone()
                };
                let slot = self.fonts.slot(&settings.font);
                let glyphs = lay_out(self.fonts.atlas(slot), &settings, RASTERS[self.raster]);
                full = full.or(glyphs.is_none().then_some(slot));
                self.laid.insert(
                    id,
                    Laid {
                        settings,
                        glyphs: glyphs.unwrap_or_default(),
                        world: Mat4::NAN,
                        vertices: Vec::new(),
                    },
                );
            }
            let Some(slot) = full else { break };
            if !self.fonts.reset(slot) {
                if self.raster + 1 == RASTERS.len() {
                    break;
                }
                // Too many different letters for this size.
                self.raster += 1;
            }
            self.laid.clear();
        }
        for (id, (.., world)) in &shown {
            if let Some(laid) = self.laid.get_mut(id) {
                laid.place(*world);
            }
        }
    }

    /// Prepare the texts of a frame ([`Self::batch`]) and their letters on
    /// the renderer.
    pub fn prepare<'s>(
        &mut self,
        renderer: &mut Renderer3d,
        texts: &BTreeMap<u32, TextMeshSettings>,
        world: impl Fn(u32) -> Option<Mat4>,
        live: impl Fn(u32) -> Option<&'s str>,
    ) -> Result<()> {
        if texts.is_empty() {
            self.laid.clear();
            return Ok(());
        }
        self.lay(texts, world, live);
        self.fonts.upload(renderer)
    }

    /// The triangles of the text on an object, to be drawn among the other
    /// flat things ([`crate::effects::SceneEffects::fill_with_texts`]).
    pub fn batch(&self, id: u32) -> Option<SpriteBatch> {
        let laid = self
            .laid
            .get(&id)
            .filter(|laid| !laid.vertices.is_empty())?;
        Some(SpriteBatch {
            texture: self.fonts.known(&laid.settings.font),
            blend: EffectBlend::Alpha,
            vertices: laid.vertices.clone(),
            ..Default::default()
        })
    }

    /// Forget the GPU texture (a new renderer).
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        self.fonts.unload(renderer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_widgets::TextAnchor;

    fn text(text: &str, alignment: TextAnchor) -> TextMeshSettings {
        TextMeshSettings {
            text: text.into(),
            size: 2.0,
            alignment,
            ..Default::default()
        }
    }

    /// (left, right, bottom, top) of what is drawn.
    fn bounds(vertices: &[EffectVertex]) -> [f32; 4] {
        let side = |axis: usize, pick: fn(f32, f32) -> f32| {
            vertices
                .iter()
                .map(|vertex| vertex.position[axis])
                .reduce(pick)
                .unwrap()
        };
        [
            side(0, f32::min),
            side(0, f32::max),
            side(1, f32::min),
            side(1, f32::max),
        ]
    }

    #[test]
    fn texts_stand_around_their_objects() {
        let mut painter = TextMeshPainter::default();
        let texts = BTreeMap::from([
            (1, text("Дверь\nOpen", TextAnchor::MiddleCenter)),
            (2, text("Ag", TextAnchor::UpperLeft)),
            (3, text("Ag", TextAnchor::LowerRight)),
        ]);
        let at = Mat4::from_translation(Vec3::new(10.0, 5.0, 1.0));
        painter.lay(&texts, |_| Some(at), |_| None);
        let shape = |id: u32| painter.batch(id).unwrap().vertices;
        assert_eq!(shape(1).len(), (5 + 4) * 6);
        let [left, right, bottom, top] = bounds(&shape(1));
        assert!((left + right - 20.0).abs() < 0.3, "{left} {right}");
        assert!(bottom < 5.0 && top > 5.0 && top - bottom < 4.5 && top - bottom > 2.0);
        let [left, _, _, top] = bounds(&shape(2));
        assert!(left >= 10.0 && top <= 5.0);
        let [_, right, bottom, _] = bounds(&shape(3));
        assert!(right <= 10.0 && bottom >= 5.0);
        // The same text at the same place keeps its triangles; moved, or
        // changed by a script, it gets new ones.
        let kept = |painter: &TextMeshPainter| painter.laid[&2].vertices.as_ptr();
        let (before, old) = (kept(&painter), shape(2));
        painter.lay(&texts, |_| Some(at), |_| None);
        assert_eq!(kept(&painter), before);
        let up = Mat4::from_translation(Vec3::new(10.0, 6.0, 1.0));
        painter.lay(&texts, |_| Some(up), |_| None);
        let moved = painter.batch(2).unwrap().vertices;
        assert_eq!(moved[0].position[1], old[0].position[1] + 1.0);
        painter.lay(&texts, |_| Some(up), |id| (id == 2).then_some("Agg"));
        assert_eq!(painter.batch(2).unwrap().vertices.len(), 18);
        // Objects out of the game and gone texts are forgotten.
        painter.lay(&texts, |id| (id != 2).then_some(up), |_| None);
        assert!(painter.batch(2).is_none() && painter.batch(1).is_some());
        painter.lay(&BTreeMap::new(), |_| Some(at), |_| None);
        assert!(painter.laid.is_empty());
    }

    #[test]
    fn many_different_letters_take_smaller_glyphs() {
        let mut painter = TextMeshPainter::default();
        let letters: String = ('!'..='~').chain('А'..='я').chain('À'..='ž').collect();
        let count = letters.chars().count();
        let texts = BTreeMap::from([(1, text(&letters, TextAnchor::MiddleCenter))]);
        painter.lay(&texts, |_| Some(Mat4::IDENTITY), |_| None);
        // In a larger atlas, or smaller ones when that is full too.
        let side = painter.fonts.atlas(0).texture().width;
        assert!(painter.raster > 0 || side > 1024, "{side}");
        assert!(painter.laid[&1].glyphs.len() > count * 9 / 10);
    }
}
