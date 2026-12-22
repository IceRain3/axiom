//! Drawing Text Meshes: texts in the scene, on their objects' XY planes,
//! unlit. Glyphs are laid out when a text changes, not every frame. Hosts
//! keep one [`TextMeshPainter`] per renderer.
use crate::effects::{TextMeshSettings, MAX_TEXT_MESHES};
use crate::ui_render::{FontAtlas, GlyphBox};
use axiom_core::Result;
use axiom_render::effects::{sprite, EffectBlend, EffectVertex, SpriteBatch, MAX_EFFECT_VERTICES};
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
}

#[derive(Default)]
pub struct TextMeshPainter {
    atlas: Option<FontAtlas>,
    atlas_handle: Option<u32>,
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
    /// Lay out the texts that changed since the last frame.
    fn prepare(&mut self, texts: &BTreeMap<u32, TextMeshSettings>) {
        self.laid.retain(|id, _| texts.contains_key(id));
        for _ in RASTERS {
            let atlas = self.atlas.get_or_insert_with(FontAtlas::new);
            let mut full = false;
            for (&id, text) in texts {
                if self
                    .laid
                    .get(&id)
                    .is_some_and(|laid| laid.settings == *text)
                {
                    continue;
                }
                let glyphs = lay_out(atlas, text, RASTERS[self.raster]);
                full |= glyphs.is_none();
                self.laid.insert(
                    id,
                    Laid {
                        settings: text.clone(),
                        glyphs: glyphs.unwrap_or_default(),
                    },
                );
            }
            if !full || self.raster + 1 == RASTERS.len() {
                break;
            }
            // Too many different letters for this size: all again, smaller.
            self.raster += 1;
            atlas.reset();
            self.laid.clear();
        }
    }

    /// Queue the texts on the renderer. `world` gives their objects'
    /// matrices (objects it does not know are skipped), `live` the texts
    /// scripts changed.
    pub fn draw<'s>(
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
        let mut worlds = Vec::new();
        let shown: BTreeMap<u32, TextMeshSettings> = texts
            .iter()
            .take(MAX_TEXT_MESHES)
            .filter_map(|(&id, settings)| {
                worlds.push((id, world(id)?));
                let mut settings = settings.clone();
                if let Some(text) = live(id) {
                    if settings.text != text {
                        settings.text = text.to_owned();
                    }
                }
                Some((id, settings))
            })
            .collect();
        self.prepare(&shown);
        let atlas = self.atlas.get_or_insert_with(FontAtlas::new);
        if atlas.take_dirty() {
            match self.atlas_handle {
                Some(handle) => renderer.replace_effect_texture(handle, atlas.texture())?,
                None => self.atlas_handle = Some(renderer.upload_effect_texture(atlas.texture())?),
            }
        }
        let frame = renderer.effects_mut();
        let used: usize = frame.sprites.iter().map(|batch| batch.vertices.len()).sum();
        let vertices = self.vertices(&worlds, MAX_EFFECT_VERTICES.saturating_sub(used));
        if !vertices.is_empty() {
            frame.sprites.push(SpriteBatch {
                texture: self.atlas_handle,
                blend: EffectBlend::Alpha,
                vertices,
            });
        }
        Ok(())
    }

    /// The triangles of the laid out texts, at most `room` vertices.
    fn vertices(&self, worlds: &[(u32, Mat4)], room: usize) -> Vec<EffectVertex> {
        let mut vertices = Vec::new();
        for (id, world) in worlds {
            let Some(laid) = self.laid.get(id) else {
                continue;
            };
            for ([x, y, w, h], [[u0, v0], [u1, v1]]) in &laid.glyphs {
                if vertices.len() + 6 > room {
                    return vertices;
                }
                let corner = |x: f32, y: f32, uv: [f32; 2]| EffectVertex {
                    position: world.transform_point3(Vec3::new(x, y, 0.0)).to_array(),
                    shape: sprite::NO_MASK,
                    color: laid.settings.color,
                    uv,
                };
                let a = corner(*x, y - h, [*u0, *v1]);
                let b = corner(x + w, y - h, [*u1, *v1]);
                let c = corner(x + w, *y, [*u1, *v0]);
                let d = corner(*x, *y, [*u0, *v0]);
                vertices.extend([a, b, c, a, c, d]);
            }
        }
        vertices
    }

    /// Forget the GPU texture (a new renderer).
    pub fn unload(&mut self, renderer: &mut Renderer3d) {
        if let Some(handle) = self.atlas_handle.take() {
            let _ = renderer.unload_effect_texture(handle);
        }
        if let Some(atlas) = &mut self.atlas {
            atlas.mark_dirty();
        }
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
        painter.prepare(&texts);
        let at = Mat4::from_translation(Vec3::new(10.0, 5.0, 1.0));
        let shape = |id: u32| painter.vertices(&[(id, at)], usize::MAX);
        assert_eq!(shape(1).len(), (5 + 4) * 6);
        let [left, right, bottom, top] = bounds(&shape(1));
        assert!((left + right - 20.0).abs() < 0.3, "{left} {right}");
        assert!(bottom < 5.0 && top > 5.0 && top - bottom < 4.5 && top - bottom > 2.0);
        let [left, _, _, top] = bounds(&shape(2));
        assert!(left >= 10.0 && top <= 5.0);
        let [_, right, bottom, _] = bounds(&shape(3));
        assert!(right <= 10.0 && bottom >= 5.0);
        // No more triangles than there is room for.
        assert_eq!(painter.vertices(&[(1, at), (2, at)], 20).len(), 18);
        // Gone texts are forgotten.
        painter.prepare(&BTreeMap::new());
        assert!(painter.laid.is_empty());
    }

    #[test]
    fn many_different_letters_take_smaller_glyphs() {
        let mut painter = TextMeshPainter::default();
        let letters: String = ('!'..='~').chain('А'..='я').chain('À'..='ž').collect();
        let count = letters.chars().count();
        painter.prepare(&BTreeMap::from([(
            1,
            text(&letters, TextAnchor::MiddleCenter),
        )]));
        assert!(painter.raster > 0);
        assert!(painter.laid[&1].glyphs.len() > count * 9 / 10);
    }
}
