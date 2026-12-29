//! Triangles of the interface in as few draws as they can be: what shares a
//! picture is drawn together, unless something between them lies over or
//! under one of them.
use axiom_render::effects::{ScreenBatch, ScreenVertex};
use std::collections::HashMap;

/// What a piece of the interface is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Paint {
    /// One colour: any atlas of letters has a white spot for it.
    Plain,
    /// The atlas of a font, by its slot.
    Letters(u32),
    /// A picture on the card.
    Picture(u32),
}

/// How many draws back something may still be put into one.
const BACK: usize = 24;
/// Side of the squares things are looked up by, in pixels.
const SQUARE: f32 = 48.0;
/// More of them are not worth a square each.
const LARGE: i32 = 256;

type Rect = [f32; 4];

fn meet(a: &Rect, b: &Rect) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

#[derive(Default)]
pub(crate) struct Region {
    /// Left, top, right, bottom of everything in it.
    whole: Option<Rect>,
    rects: Vec<Rect>,
    squares: HashMap<(i32, i32), Vec<u32>>,
    large: Vec<u32>,
    /// How many of the rectangles are in the squares.
    sorted: usize,
}

fn squares(rect: &Rect) -> [i32; 4] {
    rect.map(|part| (part / SQUARE).floor() as i32)
}

impl Region {
    pub fn len(&self) -> usize {
        self.rects.len()
    }

    pub fn add(&mut self, rect: Rect) {
        let whole = self.whole.get_or_insert(rect);
        for side in 0..2 {
            whole[side] = whole[side].min(rect[side]);
            whole[side + 2] = whole[side + 2].max(rect[side + 2]);
        }
        self.rects.push(rect);
    }

    pub fn meets(&mut self, rect: &Rect) -> bool {
        if !self.whole.as_ref().is_some_and(|whole| meet(whole, rect)) {
            return false;
        }
        if self.rects.len() <= 16 {
            return self.rects.iter().any(|own| meet(own, rect));
        }
        for at in self.sorted..self.rects.len() {
            let [left, top, right, bottom] = squares(&self.rects[at]);
            if (right - left + 1).saturating_mul(bottom - top + 1) > LARGE {
                self.large.push(at as u32);
                continue;
            }
            for y in top..=bottom {
                for x in left..=right {
                    self.squares.entry((x, y)).or_default().push(at as u32);
                }
            }
        }
        self.sorted = self.rects.len();
        let own = |at: &u32| meet(&self.rects[*at as usize], rect);
        if self.large.iter().any(own) {
            return true;
        }
        let [left, top, right, bottom] = squares(rect);
        if (right - left + 1).saturating_mul(bottom - top + 1) > LARGE {
            return self.rects.iter().any(|own| meet(own, rect));
        }
        (top..=bottom).any(|y| {
            (left..=right).any(|x| {
                let there = self.squares.get(&(x, y));
                there.is_some_and(|there| there.iter().any(own))
            })
        })
    }
}

struct Batch {
    paint: Paint,
    mask: Option<u32>,
    clip: [u32; 4],
    region: Region,
    vertices: Vec<ScreenVertex>,
}

impl Batch {
    fn takes(&self, paint: Paint, mask: Option<u32>, clip: [u32; 4]) -> bool {
        self.clip == clip
            && self.mask == mask
            && (self.paint == paint
                || matches!(
                    (self.paint, paint),
                    (Paint::Letters(_), Paint::Plain) | (Paint::Plain, Paint::Letters(_))
                ))
    }
}

/// Where the vertices of a thing are: in which batch and from where on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Placed {
    pub batch: u32,
    pub first: u32,
    pub count: u32,
    pub room: Rect,
}

/// Left, top, right and bottom of what the vertices cover.
fn bounds_of(vertices: &[ScreenVertex]) -> Rect {
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for ScreenVertex { position, .. } in vertices {
        for side in 0..2 {
            bounds[side] = bounds[side].min(position[side]);
            bounds[side + 2] = bounds[side + 2].max(position[side]);
        }
    }
    bounds
}

fn edge_of(clip: [f32; 4]) -> [u32; 4] {
    [
        clip[0].max(0.0) as u32,
        clip[1].max(0.0) as u32,
        clip[2].max(0.0).ceil() as u32,
        clip[3].max(0.0).ceil() as u32,
    ]
}

/// The part of the screen vertices cover, with a little room for other
/// digits. None: nothing of them is seen.
pub(crate) fn seen(vertices: &[ScreenVertex], clip: [f32; 4]) -> Option<Rect> {
    let edge = edge_of(clip);
    let mut bounds = bounds_of(vertices);
    for side in 0..2 {
        let end = edge[side].saturating_add(edge[side + 2]);
        bounds[side] = (bounds[side] - 2.0).max(edge[side] as f32);
        bounds[side + 2] = (bounds[side + 2] + 2.0).min(end as f32);
    }
    (!vertices.is_empty() && bounds[0] < bounds[2] && bounds[1] < bounds[3]).then_some(bounds)
}

/// Draws in the making.
#[derive(Default)]
pub(crate) struct Batches {
    batches: Vec<Batch>,
    pub count: usize,
}

impl Batches {
    /// Put the triangles of one thing in, seen in `clip` (x, y, width and
    /// height in pixels). It is over everything that was put in before.
    /// Returns where its vertices are, and the rectangle it may fill without
    /// getting into the way of others.
    pub fn add(
        &mut self,
        (paint, mask): (Paint, Option<u32>),
        clip: [f32; 4],
        vertices: &[ScreenVertex],
    ) -> Placed {
        let Some(bounds) = seen(vertices, clip) else {
            return Placed::default();
        };
        let edge = edge_of(clip);
        self.count += vertices.len();
        let mut place = None;
        for (at, batch) in self.batches.iter_mut().enumerate().rev().take(BACK) {
            if batch.takes(paint, mask, edge) {
                place = Some(at);
                break;
            }
            if batch.region.meets(&bounds) {
                break;
            }
        }
        let last = self.batches.len();
        let batch = match place {
            Some(at) => &mut self.batches[at],
            None => {
                self.batches.push(Batch {
                    paint,
                    mask,
                    clip: edge,
                    region: Region::default(),
                    vertices: Vec::new(),
                });
                &mut self.batches[last]
            }
        };
        if batch.paint == Paint::Plain {
            batch.paint = paint;
        }
        batch.region.add(bounds);
        let first = batch.vertices.len() as u32;
        batch.vertices.extend_from_slice(vertices);
        Placed {
            batch: place.unwrap_or(last) as u32,
            first,
            count: vertices.len() as u32,
            room: bounds,
        }
    }

    /// The draws, with the pictures on the card, and where each of them has
    /// something.
    pub fn finish(self, letters: impl Fn(u32) -> Option<u32>) -> (Vec<ScreenBatch>, Vec<Region>) {
        let batches = self.batches.into_iter();
        let batches = batches.map(|batch| {
            let done = ScreenBatch {
                texture: match batch.paint {
                    Paint::Plain => None,
                    Paint::Letters(slot) => letters(slot),
                    Paint::Picture(handle) => Some(handle),
                },
                mask: batch.mask,
                clip: Some(batch.clip),
                vertices: batch.vertices,
            };
            (done, batch.region)
        });
        batches.unzip()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [f32; 4] = [0.0, 0.0, 1000.0, 1000.0];

    fn put(to: &mut Batches, paint: Paint, clip: [f32; 4], [x, y, w, h]: [f32; 4]) {
        let corners = [[x, y], [x + w, y], [x + w, y + h]].map(|position| ScreenVertex {
            position,
            uv: [0.0; 2],
            color: [1.0; 4],
            mask: [0.5; 2],
        });
        to.add((paint, None), clip, &corners);
    }

    fn sizes(batches: Batches) -> Vec<(Option<u32>, usize)> {
        let done = batches.finish(|slot| Some(100 + slot)).0;
        let sizes = done.iter().map(|one| (one.texture, one.vertices.len() / 3));
        sizes.collect()
    }

    #[test]
    fn cells_side_by_side_are_two_draws() {
        let mut to = Batches::default();
        for at in 0..400 {
            let (x, y) = ((at % 20) as f32 * 50.0, (at / 20) as f32 * 50.0);
            put(&mut to, Paint::Picture(7), ALL, [x, y, 48.0, 48.0]);
            put(
                &mut to,
                Paint::Letters(0),
                ALL,
                [x + 5.0, y + 5.0, 30.0, 20.0],
            );
        }
        assert_eq!(sizes(to), [(Some(7), 400), (Some(100), 400)]);
    }

    #[test]
    fn what_lies_over_another_stays_over_it() {
        // A picture, a text on it, and a picture over that text.
        let mut to = Batches::default();
        put(&mut to, Paint::Picture(7), ALL, [0.0, 0.0, 50.0, 50.0]);
        put(&mut to, Paint::Letters(0), ALL, [10.0, 10.0, 20.0, 20.0]);
        put(&mut to, Paint::Picture(7), ALL, [25.0, 25.0, 50.0, 50.0]);
        // One that only touches the text goes under it.
        put(&mut to, Paint::Picture(7), ALL, [100.0, 10.0, 20.0, 20.0]);
        let all = [(Some(7), 1), (Some(100), 1), (Some(7), 2)];
        assert_eq!(sizes(to), all);
        // The same when there are many things to look through.
        let mut to = Batches::default();
        put(&mut to, Paint::Picture(7), ALL, [0.0, 0.0, 1000.0, 900.0]);
        for at in 0..100 {
            put(
                &mut to,
                Paint::Letters(0),
                ALL,
                [at as f32 * 9.0, 500.0, 8.0, 8.0],
            );
        }
        put(&mut to, Paint::Picture(7), ALL, [0.0, 0.0, 900.0, 490.0]);
        put(&mut to, Paint::Picture(7), ALL, [450.0, 505.0, 2.0, 1.0]);
        let all = [(Some(7), 2), (Some(100), 100), (Some(7), 1)];
        assert_eq!(sizes(to), all);
    }

    #[test]
    fn plain_colours_are_drawn_with_letters() {
        let mut to = Batches::default();
        for at in 0..10 {
            let x = at as f32 * 10.0;
            put(&mut to, Paint::Plain, ALL, [x, 0.0, 50.0, 50.0]);
            put(&mut to, Paint::Letters(3), ALL, [x, 0.0, 50.0, 50.0]);
        }
        assert_eq!(sizes(to), [(Some(103), 20)]);
        // Not with those of another font, or behind another edge.
        let mut to = Batches::default();
        put(&mut to, Paint::Letters(1), ALL, [0.0, 0.0, 50.0, 50.0]);
        put(&mut to, Paint::Letters(2), ALL, [0.0, 0.0, 50.0, 50.0]);
        let half = [0.0, 0.0, 25.0, 25.0];
        put(&mut to, Paint::Letters(2), half, [0.0, 0.0, 50.0, 50.0]);
        // What is beyond its edge is not drawn at all.
        put(&mut to, Paint::Plain, half, [30.0, 0.0, 50.0, 50.0]);
        assert_eq!(sizes(to), [(Some(101), 1), (Some(102), 1), (Some(102), 1)]);
    }
}
