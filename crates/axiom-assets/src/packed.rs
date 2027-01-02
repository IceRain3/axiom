//! Pictures as graphics cards take them: blocks of 4 by 4 pixels in 16 bytes
//! (BC7), with all smaller copies. A quarter of the memory, and nothing to
//! unpack or to halve when a game starts. Made when a game is built, beside
//! the picture they are of.
//!
//! Maps of normals are written in BC5: how far they lean in each of two ways
//! by itself, in eight steps; the shader finds the third.
//!
//! Only the sixth way of BC7 to write a block is used: two colours with four
//! parts of seven bits and one each, and for every pixel one of 16 steps
//! between them. It keeps soft pictures, which most are, within one or two of
//! 255, and its sixteen steps hold edges.
use crate::{import, Texture};
use axiom_core::{Error, Result};
use rayon::prelude::*;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

const MAGIC: [u8; 8] = *b"AXPIC\0\x07\x01";
const HEAD: usize = 24;
/// Smaller ones are not worth it, and small pictures are drawn pixel by pixel.
const LEAST: u32 = 128;

/// What the numbers of a picture are: their mean is not the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Meaning {
    /// Colours as screens show them.
    Colors,
    /// Roughness and the like.
    Numbers,
    /// Which way a surface leans: red and green are kept, blue follows from
    /// them.
    Normals,
}

impl From<bool> for Meaning {
    /// Whether they are colours.
    fn from(colors: bool) -> Self {
        if colors {
            Self::Colors
        } else {
            Self::Numbers
        }
    }
}

/// A picture in blocks.
#[derive(Debug)]
pub struct Packed {
    pub width: u32,
    pub height: u32,
    pub meaning: Meaning,
    /// The picture and its smaller copies down to one pixel, one after
    /// another.
    pub blocks: Vec<u8>,
}

/// Blocks across or down for so many pixels.
pub fn blocks(pixels: u32) -> u32 {
    pixels.div_ceil(4)
}

/// How many sizes a picture has, down to one pixel.
pub fn levels(width: u32, height: u32) -> u32 {
    u32::BITS - width.max(height).leading_zeros()
}

/// A size `level` halvings below another.
pub fn halved(size: u32, level: u32) -> u32 {
    (size >> level).max(1)
}

fn bytes(width: u32, height: u32) -> usize {
    blocks(width) as usize * blocks(height) as usize * 16
}

fn all_bytes(width: u32, height: u32) -> usize {
    let each = |level| bytes(halved(width, level), halved(height, level));
    (0..levels(width, height)).map(each).sum()
}

/// Whether a picture is worth it, and made of whole blocks: cards take no
/// others.
fn fits(width: u32, height: u32) -> bool {
    width.min(height) >= LEAST && width.is_multiple_of(4) && height.is_multiple_of(4)
}

/// Where the packed picture of a file is.
pub fn beside(file: &Path, meaning: Meaning) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(match meaning {
        Meaning::Colors => ".colors.axpic",
        Meaning::Numbers => ".numbers.axpic",
        Meaning::Normals => ".normals.axpic",
    });
    name.into()
}

impl Packed {
    /// None for a picture that stays as it is: too small, or with a side
    /// that is not made of whole blocks, which cards do not take.
    pub fn of(texture: &Texture, meaning: Meaning) -> Option<Self> {
        let (width, height) = (texture.width, texture.height);
        if !fits(width, height) {
            return None;
        }
        let mut blocks = vec![0; all_bytes(width, height)];
        let mut at = bytes(width, height);
        write(&texture.rgba, [width, height], &mut blocks[..at], meaning);
        let mut before: Option<Level> = None;
        for _ in 1..levels(width, height) {
            let next = match &before {
                None => Level::below(texture, meaning),
                Some(before) => before.half(),
            };
            let before = before.insert(next);
            let size = bytes(before.width, before.height);
            let rgba = before.pixels(meaning);
            let own = &mut blocks[at..at + size];
            write(&rgba, [before.width, before.height], own, meaning);
            at += size;
        }
        Some(Self {
            width,
            height,
            meaning,
            blocks,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut all = Vec::with_capacity(HEAD + self.blocks.len());
        all.extend_from_slice(&MAGIC);
        all.extend_from_slice(&self.width.to_le_bytes());
        all.extend_from_slice(&self.height.to_le_bytes());
        all.extend_from_slice(&(self.blocks.len() as u64).to_le_bytes());
        all.extend_from_slice(&self.blocks);
        all
    }

    /// Width and height, of the beginning of a file.
    fn head(head: &[u8]) -> Result<[u32; 2]> {
        let broken = || Error("not a packed picture, or a broken one: build the game again".into());
        let number = |at: usize| {
            let part = head.get(at..at + 4)?;
            Some(u32::from_le_bytes(part.try_into().ok()?))
        };
        let sizes = number(8)
            .zip(number(12))
            .filter(|_| head.starts_with(&MAGIC));
        let (width, height) = sizes.ok_or_else(broken)?;
        let whole =
            |side: u32| (4..=crate::MAX_TEXTURE_SIDE).contains(&side) && side.is_multiple_of(4);
        let count = number(16).map(u64::from).zip(number(20).map(u64::from));
        let count = count.map(|(low, high)| low | high << 32);
        if !(whole(width) && whole(height)) || count != Some(all_bytes(width, height) as u64) {
            return Err(broken());
        }
        Ok([width, height])
    }

    /// The size a file says it has, without the rest of it.
    pub fn size_of(file: &Path) -> Result<[u32; 2]> {
        use std::io::Read;
        let mut head = [0; HEAD];
        let mut file = std::fs::File::open(file).map_err(import::io_error)?;
        file.read_exact(&mut head).map_err(import::io_error)?;
        Self::head(&head)
    }

    /// The packed picture beside a file.
    pub fn read(file: &Path, meaning: Meaning) -> Result<Self> {
        let file = &beside(file, meaning);
        let named = |error: Error| Error(format!("{}: {error}", file.display()));
        let mut bytes = std::fs::read(file)
            .map_err(import::io_error)
            .map_err(named)?;
        let [width, height] = Self::head(&bytes).map_err(named)?;
        if bytes.len() != HEAD + all_bytes(width, height) {
            return Err(named(Error("the packed picture is cut off".into())));
        }
        bytes.drain(..HEAD);
        Ok(Self {
            width,
            height,
            meaning,
            blocks: bytes,
        })
    }

    /// The blocks of one size.
    pub fn level(&self, level: u32) -> &[u8] {
        let size = |level| bytes(halved(self.width, level), halved(self.height, level));
        let from: usize = (0..level).map(size).sum();
        &self.blocks[from..from + size(level)]
    }
}

/// What the pictures are that a part of a project names: a material, the
/// manifest of a mesh, or anything they are in.
pub fn meanings(value: &serde_json::Value, found: &mut BTreeSet<(String, Meaning)>) {
    use serde_json::Value;
    match value {
        Value::Array(all) => all.iter().for_each(|value| meanings(value, found)),
        Value::Object(all) => {
            let custom = all.get("shader").is_some_and(|shader| shader == "custom");
            // A shader of the game may look at all of a normal.
            let normals = if custom {
                Meaning::Numbers
            } else {
                Meaning::Normals
            };
            for (key, value) in all {
                let meaning = match key.as_str() {
                    "albedo" | "texture" | "emissive_map" | "emissive" => Meaning::Colors,
                    "normal" => normals,
                    "metallic_map" | "roughness_map" | "occlusion_map" | "metallic"
                    | "roughness" | "occlusion" => Meaning::Numbers,
                    "normal_map" => {
                        // That of a mesh: how strong it is, and the picture.
                        let texture = value.get("texture").and_then(Value::as_str);
                        found.extend(texture.map(|path| (path.to_owned(), normals)));
                        continue;
                    }
                    _ => {
                        meanings(value, found);
                        continue;
                    }
                };
                match value.as_str() {
                    Some(path) => drop(found.insert((path.to_owned(), meaning))),
                    None => meanings(value, found),
                }
            }
        }
        _ => {}
    }
}

/// Write packed pictures beside those in `root`. What was packed before is
/// taken from `kept`, when it is the same picture. Returns how many there are.
pub fn write_beside(
    root: &Path,
    pictures: &BTreeSet<(String, Meaning)>,
    kept: Option<&Path>,
) -> Result<usize> {
    let mut count = 0;
    for (path, meaning) in pictures {
        // Others are names of materials or of pictures of the engine.
        let Ok(file) = crate::surfaces::resource_path(root, path) else {
            continue;
        };
        let named = |error: Error| Error(format!("{path}: {error}"));
        let Ok([width, height]) = import::picture_size(&file) else {
            continue;
        };
        if !fits(width, height) {
            continue;
        }
        let bytes = import::read(&file, crate::picture::MAX_FILE_BYTES).map_err(named)?;
        let to = beside(&file, *meaning);
        let mut hash = std::hash::DefaultHasher::new();
        (MAGIC, *meaning, &bytes).hash(&mut hash);
        let known = kept.map(|kept| kept.join(format!("{:016x}.axpic", hash.finish())));
        let known = known.as_ref();
        if let Some(known) = known.filter(|known| Packed::size_of(known) == Ok([width, height])) {
            std::fs::copy(known, &to)
                .map_err(import::io_error)
                .map_err(named)?;
        } else {
            let texture = crate::decode_texture(&bytes).map_err(named)?;
            drop(bytes);
            let Some(packed) = Packed::of(&texture, *meaning) else {
                continue;
            };
            let bytes = packed.to_bytes();
            std::fs::write(&to, &bytes)
                .map_err(import::io_error)
                .map_err(named)?;
            if let Some(known) = known {
                // Without it the next build packs the picture again.
                let _ = std::fs::create_dir_all(known.parent().unwrap_or(known))
                    .and_then(|()| std::fs::write(known, &bytes));
            }
        }
        count += 1;
    }
    Ok(count)
}

/// A picture in light, or in its numbers, for the next smaller one.
struct Level {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

fn light(value: u8) -> f32 {
    static TABLE: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|value| {
            let value = value as f32 / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    TABLE[usize::from(value)]
}

fn shade(light: f32) -> u8 {
    let value = if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    };
    (value * 255.0 + 0.5) as u8
}

impl Level {
    /// Half the size of a picture.
    fn below(texture: &Texture, meaning: Meaning) -> Self {
        let pixels = texture.rgba.as_chunks::<4>().0;
        let read = |at: usize| {
            let pixel = pixels[at];
            match meaning {
                Meaning::Colors => [
                    light(pixel[0]),
                    light(pixel[1]),
                    light(pixel[2]),
                    f32::from(pixel[3]) / 255.0,
                ],
                _ => pixel.map(|part| f32::from(part) / 255.0),
            }
        };
        Self::half_of(texture.width, texture.height, read)
    }

    fn half(&self) -> Self {
        Self::half_of(self.width, self.height, |at| self.pixels[at])
    }

    /// Each pixel is the mean of all it covers, those at its edges by their
    /// share, as the card does it.
    fn half_of(wide: u32, high: u32, read: impl Fn(usize) -> Pixel + Sync) -> Self {
        let (width, height) = ((wide / 2).max(1), (high / 2).max(1));
        // Which pixels one covers along a side, and with what share.
        let cover = |whole: u32, half: u32| -> Vec<Vec<(usize, f32)>> {
            let scale = whole as f32 / half as f32;
            let one = |at: u32| {
                let (low, high) = (at as f32 * scale, (at + 1) as f32 * scale);
                let all = low as u32..(high.ceil() as u32).min(whole);
                all.map(|own| {
                    let part = (own as f32 + 1.0).min(high) - (own as f32).max(low);
                    (own as usize, part / scale)
                })
                .filter(|(_, share)| *share > 1e-3)
                .collect()
            };
            (0..half).map(one).collect()
        };
        let (across, down) = (cover(wide, width), cover(high, height));
        let mut pixels = vec![[0.0; 4]; width as usize * height as usize];
        let rows = pixels.par_chunks_mut(width as usize).zip(&down);
        rows.for_each(|(row, down)| {
            for (pixel, across) in row.iter_mut().zip(&across) {
                for (y, one) in down {
                    for (x, other) in across {
                        let from = read(y * wide as usize + x);
                        for (sum, part) in pixel.iter_mut().zip(from) {
                            *sum += part * one * other;
                        }
                    }
                }
            }
        });
        Self {
            width,
            height,
            pixels,
        }
    }

    fn pixels(&self, meaning: Meaning) -> Vec<u8> {
        let part = |value: f32| (value * 255.0 + 0.5) as u8;
        let mut rgba = vec![0; self.pixels.len() * 4];
        let all = rgba.as_chunks_mut::<4>().0.par_iter_mut();
        all.zip(&self.pixels).for_each(|(into, pixel)| {
            let [x, y, z, w] = *pixel;
            *into = match meaning {
                Meaning::Colors => [shade(x), shade(y), shade(z), part(w)],
                _ => [part(x), part(y), part(z), part(w)],
            };
        });
        rgba
    }
}

/// Write a picture in blocks; those past its edges repeat the last pixels.
fn write(rgba: &[u8], [width, height]: [u32; 2], into: &mut [u8], meaning: Meaning) {
    let (width, height) = (width as usize, height as usize);
    let across = blocks(width as u32) as usize;
    let pixels = rgba.as_chunks::<4>().0;
    let rows = into.par_chunks_mut(across * 16).enumerate();
    rows.for_each(|(row, into)| {
        for (at, block) in into.as_chunks_mut::<16>().0.iter_mut().enumerate() {
            let own: [[u8; 4]; 16] = std::array::from_fn(|pixel| {
                let x = (at * 4 + pixel % 4).min(width - 1);
                let y = (row * 4 + pixel / 4).min(height - 1);
                pixels[y * width + x]
            });
            if meaning == Meaning::Normals {
                let (red, green) = block.split_at_mut(8);
                red.copy_from_slice(&lean(own.map(|pixel| pixel[0])));
                green.copy_from_slice(&lean(own.map(|pixel| pixel[1])));
            } else {
                *block = pack(&own.map(|pixel| pixel.map(f32::from)));
            }
        }
    });
}

/// Write one number of 16 pixels in eight bytes: the largest, the smallest,
/// and for each pixel one of the eight steps from one to the other.
fn lean(values: [u8; 16]) -> [u8; 8] {
    let high = values.iter().copied().max().unwrap_or(0);
    let low = values.iter().copied().min().unwrap_or(0);
    let mut bits = u64::from(high) | u64::from(low) << 8;
    let range = u32::from(high - low);
    if range > 0 {
        for (at, value) in values.into_iter().enumerate() {
            let down = (u32::from(high - value) * 14 + range) / (range * 2);
            // The ends come first, then the steps between them.
            let code = match down {
                0 => 0,
                7 => 1,
                step => u64::from(step) + 1,
            };
            bits |= code << (16 + at * 3);
        }
    }
    bits.to_le_bytes()
}

/// The share of the second colour in a step, of 64.
const SHARES: [u32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

type Pixel = [f32; 4];

fn dot(a: &Pixel, b: &Pixel) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
}

/// Two colours as they are written: seven bits a part, and the last bit,
/// which all parts of one share.
#[derive(Clone, Copy)]
struct Ends {
    parts: [[u8; 4]; 2],
    last: [u8; 2],
}

impl Ends {
    /// The nearest that can be written. `opaque`: the last bit has to be set,
    /// or nothing would be wholly so.
    fn near(ends: &[Pixel; 2], opaque: bool) -> Self {
        let mut own = Self {
            parts: [[0; 4]; 2],
            last: [0; 2],
        };
        for (end, wanted) in ends.iter().enumerate() {
            let mut best = f32::INFINITY;
            for last in u8::from(opaque)..2 {
                let parts = wanted
                    .map(|part| ((part - f32::from(last)) * 0.5 + 0.5).clamp(0.0, 127.0) as u8);
                let wrong: f32 = parts
                    .iter()
                    .zip(wanted)
                    .map(|(part, wanted)| (f32::from(part << 1 | last) - wanted).powi(2))
                    .sum();
                if wrong < best {
                    best = wrong;
                    (own.parts[end], own.last[end]) = (parts, last);
                }
            }
        }
        own
    }

    fn colors(&self) -> [[u32; 4]; 2] {
        let whole = |end: usize| self.parts[end].map(|part| u32::from(part << 1 | self.last[end]));
        [whole(0), whole(1)]
    }

    /// The step nearest to each pixel, and how wrong all are together.
    fn steps(&self, pixels: &[Pixel; 16]) -> ([u8; 16], f32) {
        let [a, b] = self.colors();
        let palette: [Pixel; 16] = SHARES.map(|share| {
            std::array::from_fn(|part| {
                (((64 - share) * a[part] + share * b[part] + 32) >> 6) as f32
            })
        });
        let from = a.map(|part| part as f32);
        let way: Pixel = std::array::from_fn(|part| b[part] as f32 - from[part]);
        let length = dot(&way, &way);
        let scale = if length > 0.0 { 15.0 / length } else { 0.0 };
        let mut steps = [0; 16];
        let mut wrong = 0.0;
        for (step, pixel) in steps.iter_mut().zip(pixels) {
            let away: Pixel = std::array::from_fn(|part| pixel[part] - from[part]);
            let near = (dot(&away, &way) * scale + 0.5).clamp(0.0, 15.0) as usize;
            // The steps are not quite even: one beside it may be nearer.
            let mut best = (f32::INFINITY, near);
            let beside = palette.iter().enumerate().skip(near.max(1) - 1).take(3);
            for (at, color) in beside {
                let off: Pixel = std::array::from_fn(|part| color[part] - pixel[part]);
                let off = dot(&off, &off);
                if off < best.0 {
                    best = (off, at);
                }
            }
            wrong += best.0;
            *step = best.1 as u8;
        }
        (steps, wrong)
    }

    fn write(mut self, mut steps: [u8; 16]) -> [u8; 16] {
        // The first step is written without its highest bit.
        if steps[0] >= 8 {
            self.parts.swap(0, 1);
            self.last.swap(0, 1);
            steps = steps.map(|step| 15 - step);
        }
        let mut bits = 1u128 << 6;
        let mut at = 7;
        let mut put = |value: u8, count: u32| {
            bits |= u128::from(value) << at;
            at += count;
        };
        for part in 0..4 {
            put(self.parts[0][part], 7);
            put(self.parts[1][part], 7);
        }
        put(self.last[0], 1);
        put(self.last[1], 1);
        put(steps[0], 3);
        steps[1..].iter().for_each(|step| put(*step, 4));
        bits.to_le_bytes()
    }
}

/// Write 16 pixels in 16 bytes.
fn pack(pixels: &[Pixel; 16]) -> [u8; 16] {
    let opaque = pixels.iter().all(|pixel| pixel[3] == 255.0);
    let mut middle = [0.0; 4];
    for pixel in pixels {
        for (sum, part) in middle.iter_mut().zip(pixel) {
            *sum += part / 16.0;
        }
    }
    // Which way the colours differ the most: the matrix of how they vary,
    // times itself a few times.
    let away = pixels.map(|pixel| std::array::from_fn(|part| pixel[part] - middle[part]));
    let mut vary = [[0.0f32; 4]; 4];
    for own in &away {
        let own: &Pixel = own;
        for (row, one) in vary.iter_mut().zip(own) {
            for (sum, other) in row.iter_mut().zip(own) {
                *sum += one * other;
            }
        }
    }
    let widest = (0..4).max_by(|a, b| vary[*a][*a].total_cmp(&vary[*b][*b]));
    let mut way: Pixel = vary[widest.unwrap_or(0)];
    for _ in 0..6 {
        let next: Pixel = std::array::from_fn(|row| dot(&vary[row], &way));
        let most = next.iter().fold(0.0f32, |most, part| most.max(part.abs()));
        if most < 1e-6 {
            break;
        }
        way = next.map(|part| part / most);
    }
    let length = dot(&way, &way).sqrt();
    if length < 1e-6 {
        // One colour: nothing but that it has to be written.
        let ends = Ends::near(&[middle; 2], opaque);
        return ends.write([0; 16]);
    }
    let way = way.map(|part| part / length);
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for own in &away {
        let along = dot(own, &way);
        (low, high) = (low.min(along), high.max(along));
    }
    let end = |along: f32| -> Pixel {
        std::array::from_fn(|part| (middle[part] + way[part] * along).clamp(0.0, 255.0))
    };
    let mut best = Ends::near(&[end(low), end(high)], opaque);
    let (mut steps, mut wrong) = best.steps(pixels);
    for _ in 0..2 {
        // The two colours that are the least wrong with these steps.
        let Some(ends) = fit(pixels, &steps) else {
            break;
        };
        let next = Ends::near(&ends, opaque);
        let (next_steps, next_wrong) = next.steps(pixels);
        if next_wrong >= wrong {
            break;
        }
        (best, steps, wrong) = (next, next_steps, next_wrong);
    }
    best.write(steps)
}

/// The two colours that come nearest to the pixels with the steps they have.
fn fit(pixels: &[Pixel; 16], steps: &[u8; 16]) -> Option<[Pixel; 2]> {
    let (mut aa, mut ab, mut bb) = (0.0f32, 0.0f32, 0.0f32);
    let (mut a, mut b) = ([0.0f32; 4], [0.0f32; 4]);
    for (pixel, step) in pixels.iter().zip(steps) {
        let share = SHARES[usize::from(*step)] as f32 / 64.0;
        let rest = 1.0 - share;
        aa += rest * rest;
        ab += rest * share;
        bb += share * share;
        for part in 0..4 {
            a[part] += rest * pixel[part];
            b[part] += share * pixel[part];
        }
    }
    let size = aa * bb - ab * ab;
    if size.abs() < 1e-4 {
        return None;
    }
    let solve =
        |one: f32, other: f32, a: f32, b: f32| ((a * one - b * other) / size).clamp(0.0, 255.0);
    Some([
        std::array::from_fn(|part| solve(bb, ab, a[part], b[part])),
        std::array::from_fn(|part| solve(aa, ab, b[part], a[part])),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpack(packed: &Packed, level: u32) -> Vec<u8> {
        let normals = packed.meaning == Meaning::Normals;
        let (width, height) = (halved(packed.width, level), halved(packed.height, level));
        let packed = packed.level(level);
        let (width, height) = (width as usize, height as usize);
        let mut rgba = vec![0; width * height * 4];
        let across = blocks(width as u32) as usize;
        for (at, block) in packed.as_chunks::<16>().0.iter().enumerate() {
            let mut own = [0; 64];
            if normals {
                let mut two = [0; 32];
                bcdec_rs::bc5(block, &mut two, 8, false);
                for (into, own) in own
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(two.as_chunks::<2>().0)
                {
                    let [a, b] = own.map(|part| f32::from(part) / 127.5 - 1.0);
                    let z = (1.0 - a * a - b * b).max(0.0).sqrt();
                    *into = [own[0], own[1], (z * 127.5 + 127.5).round() as u8, 255];
                }
            } else {
                bcdec_rs::bc7(block, &mut own, 16);
            }
            for (pixel, color) in own.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (at % across * 4 + pixel % 4, at / across * 4 + pixel / 4);
                if x < width && y < height {
                    rgba[(y * width + x) * 4..][..4].copy_from_slice(color);
                }
            }
        }
        rgba
    }

    /// How near two pictures are (decibels; above 40 nobody sees it).
    fn near(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        let wrong: f64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2))
            .sum();
        10.0 * (255.0 * 255.0 * a.len() as f64 / wrong.max(1e-9)).log10()
    }

    fn picture(width: u32, height: u32, color: impl Fn(f32, f32) -> [f32; 4]) -> Texture {
        let all = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        let rgba = all.flat_map(|(x, y)| {
            color(x as f32, y as f32).map(|part| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
        });
        Texture {
            width,
            height,
            rgba: rgba.collect(),
        }
    }

    #[test]
    fn packed_pictures_look_the_same_in_every_size() {
        let soft = |x: f32, y: f32| {
            [
                0.5 + 0.5 * (x * 0.03).sin(),
                0.5 + 0.4 * (y * 0.05).cos(),
                0.3 + 0.3 * ((x + y) * 0.02).sin(),
                1.0,
            ]
        };
        let normals = |x: f32, y: f32| {
            let (a, b) = ((x * 0.2).sin() * 0.4, (y * 0.15).cos() * 0.4);
            let z = (1.0f32 - a * a - b * b).sqrt();
            [a * 0.5 + 0.5, b * 0.5 + 0.5, z * 0.5 + 0.5, 1.0]
        };
        let edge = |x: f32, y: f32| {
            let on = ((x / 24.0).floor() + (y / 24.0).floor()) % 2.0 == 0.0;
            [
                0.1,
                if on { 0.9 } else { 0.1 },
                0.4,
                if on { 1.0 } else { 0.0 },
            ]
        };
        for (name, texture, meaning, least) in [
            ("soft", picture(256, 128, soft), Meaning::Colors, 42.0),
            (
                "normals",
                picture(256, 256, normals),
                Meaning::Normals,
                44.0,
            ),
            ("edges", picture(192, 132, edge), Meaning::Colors, 40.0),
        ] {
            let packed = Packed::of(&texture, meaning).unwrap();
            let same = unpack(&packed, 0);
            let near_ = near(&texture.rgba, &same);
            assert!(near_ > least, "{name}: {near_:.1}");
            // A smaller one is the mean of the larger.
            let small = unpack(&packed, 2);
            let halves = Level::below(&texture, meaning).half().pixels(meaning);
            let near_ = near(&halves, &small);
            assert!(near_ > 33.0, "{name}: small {near_:.1}");
            let count = levels(texture.width, texture.height);
            assert_eq!(packed.level(count - 1).len(), 16);
            let all: usize = (0..count).map(|level| packed.level(level).len()).sum();
            assert_eq!(all, packed.blocks.len());
        }
    }

    #[test]
    fn whole_colours_stay_what_they_are() {
        for color in [
            [1.0; 4],
            [0.0, 0.0, 0.0, 1.0],
            [0.0; 4],
            [1.0, 0.0, 0.0, 1.0],
        ] {
            let texture = picture(128, 128, |_, _| color);
            let packed = Packed::of(&texture, Meaning::Colors).unwrap();
            let same = unpack(&packed, 3);
            let most = same.iter().zip(&texture.rgba);
            let most = most.map(|(a, b)| a.abs_diff(*b)).max();
            // All parts of a colour share their last bit.
            assert!(most <= Some(1), "{color:?}: {most:?}");
            assert!(color[3] < 1.0 || same[3] == 255, "opaque stays opaque");
        }
    }

    #[test]
    fn a_light_mean_is_one_of_light() {
        let half = picture(128, 128, |x, _| [if x % 2.0 == 0.0 { 1.0 } else { 0.0 }; 4]);
        let mean = |meaning| Level::below(&half, meaning).pixels(meaning)[0];
        assert_eq!(mean(Meaning::Numbers), 128);
        assert_eq!(mean(Meaning::Colors), 188);
    }

    #[test]
    fn small_odd_and_broken_ones_are_left() {
        let gray = |_: f32, _: f32| [0.5; 4];
        for (width, height) in [(64, 512), (130, 128), (128, 129)] {
            assert!(Packed::of(&picture(width, height, gray), Meaning::Colors).is_none());
        }
        let root = std::env::temp_dir().join(format!("axiom-packed-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = beside(&root.join("a.png"), Meaning::Numbers);
        assert!(file.ends_with("a.png.numbers.axpic"));
        let packed = Packed::of(&picture(128, 256, gray), Meaning::Numbers).unwrap();
        let bytes = packed.to_bytes();
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(Packed::size_of(&file).unwrap(), [128, 256]);
        assert_eq!(
            Packed::read(&root.join("a.png"), Meaning::Numbers)
                .unwrap()
                .blocks,
            packed.blocks
        );
        std::fs::write(&file, &bytes[..bytes.len() - 1]).unwrap();
        assert!(Packed::read(&root.join("a.png"), Meaning::Numbers)
            .unwrap_err()
            .0
            .contains("cut off"));
        for broken in [&bytes[..10], b"not at all a packed picture"] {
            std::fs::write(&file, broken).unwrap();
            assert!(
                Packed::size_of(&file).is_err()
                    && Packed::read(&root.join("a.png"), Meaning::Numbers).is_err()
            );
        }
        let mut huge = bytes;
        huge[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        std::fs::write(&file, huge).unwrap();
        assert!(Packed::read(&root.join("a.png"), Meaning::Numbers)
            .unwrap_err()
            .0
            .contains("broken"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_build_finds_what_pictures_are_and_packs_each_once() {
        let root = std::env::temp_dir().join(format!("axiom-pack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Textures")).unwrap();
        let save = |name: &str, width: u32, shade: u8| {
            let image = image::RgbaImage::from_pixel(width, 128, image::Rgba([shade, 9, 9, 255]));
            image.save(root.join("Textures").join(name)).unwrap();
        };
        save("wall.png", 128, 10);
        save("wall_n.png", 256, 20);
        save("small.png", 64, 30);
        save("lamp.png", 128, 40);
        let scene = serde_json::json!({
            "materials": {"Wall": {
                "shader": "standard",
                "albedo": "Textures/wall.png",
                "normal": "Textures/wall_n.png",
                "roughness_map": "Textures/small.png",
            }},
            "deep": [{"shader": "custom", "normal": "Textures/lamp.png"}],
            "meshes": {"texture": "builtin-white", "normal_map": {"texture": "Textures/gone.png"}},
            "metallic": 0.5,
        });
        let mut found = BTreeSet::new();
        meanings(&scene, &mut found);
        let wanted = [
            ("Textures/gone.png", Meaning::Normals),
            ("Textures/lamp.png", Meaning::Numbers),
            ("Textures/small.png", Meaning::Numbers),
            ("Textures/wall.png", Meaning::Colors),
            ("Textures/wall_n.png", Meaning::Normals),
            ("builtin-white", Meaning::Colors),
        ];
        let wanted = wanted.map(|(path, meaning)| (path.to_owned(), meaning));
        assert_eq!(found, wanted.into());
        let kept = root.join("kept");
        assert_eq!(write_beside(&root, &found, Some(&kept)).unwrap(), 3);
        let normals = beside(&root.join("Textures/wall_n.png"), Meaning::Normals);
        assert_eq!(Packed::size_of(&normals).unwrap(), [256, 128]);
        assert_eq!(std::fs::read_dir(&kept).unwrap().count(), 3);
        // The second time nothing is packed: what is kept is taken as it is.
        for file in std::fs::read_dir(&kept).unwrap() {
            let file = file.unwrap().path();
            let mut bytes = std::fs::read(&file).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            std::fs::write(file, bytes).unwrap();
        }
        let before = std::fs::read(&normals).unwrap();
        assert_eq!(write_beside(&root, &found, Some(&kept)).unwrap(), 3);
        assert_ne!(std::fs::read(&normals).unwrap(), before);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[ignore = "a measurement"]
    fn how_long_and_how_near() {
        let noisy = picture(2048, 2048, |x, y| {
            let grain = ((x * 12.9898 + y * 78.233).sin() * 43758.547).fract() * 0.1;
            [
                0.5 + 0.3 * (x * 0.01).sin() + grain,
                0.4 + 0.3 * (y * 0.02).cos() + grain,
                0.3 + 0.2 * ((x + y) * 0.05).sin() - grain,
                1.0,
            ]
        });
        for (name, scale) in [("soft", 0.1f32), ("rough", 0.5), ("very rough", 1.0)] {
            let normals = picture(512, 512, |x, y| {
                let a = ((x * scale).sin() + (y * scale * 0.37).cos()) * 0.3;
                let b = ((y * scale * 1.1).sin() - (x * scale * 0.41).cos()) * 0.3;
                let z = (1.0f32 - a * a - b * b).sqrt();
                [a * 0.5 + 0.5, b * 0.5 + 0.5, z * 0.5 + 0.5, 1.0]
            });
            let packed = Packed::of(&normals, Meaning::Normals).unwrap();
            let near = near(&normals.rgba, &unpack(&packed, 0));
            println!("{name} normals {near:.1} dB");
        }
        let start = std::time::Instant::now();
        let packed = Packed::of(&noisy, Meaning::Colors).unwrap();
        let time = start.elapsed();
        let near = near(&noisy.rgba, &unpack(&packed, 0));
        println!("2048 x 2048 in {time:?}, {near:.1} dB");
    }
}
