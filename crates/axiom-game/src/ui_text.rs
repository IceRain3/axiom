//! Fonts and lines of the interface's texts, the same for the layout, which
//! asks how large a text is, and for the painter, which draws its letters.
use crate::jobs::Job;
use crate::ui::{Sizes, UiComponents};
use crate::ui_widgets::{
    HorizontalOverflow, ImageSettings, ImageType, Said, TextSettings, VerticalOverflow,
    WidgetRuntime,
};
use ab_glyph::{Font, FontArc, GlyphId, PxScale, ScaleFont};
use axiom_core::{Error, Result};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

/// Largest font file.
const MAX_FONT_BYTES: u64 = 32 * 1024 * 1024;
/// Rounding of sums is no reason to go to the next line.
const HAIR: f32 = 0.01;

/// A font with those that stand in for letters it lacks.
pub(crate) struct Face {
    fonts: Vec<FontArc>,
    /// How high a line of each is for letters of the size 1.
    lines: Vec<f32>,
}

/// Letters no font has: those to tell of, and all that were told.
static LACKING: Mutex<(String, BTreeSet<char>)> = Mutex::new((String::new(), BTreeSet::new()));

/// The letters that no font had since the last time, each of them once.
pub(crate) fn take_lacking() -> Option<String> {
    let letters = std::mem::take(&mut held(&LACKING).0);
    (!letters.is_empty())
        .then(|| format!("no font has these letters: {letters}; give the text a font with them"))
}

/// How large letters are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Size {
    /// Of a line of the main font, in units of the canvas.
    pub line: f32,
    /// Letters that stand in are as large as those of the main font; before
    /// that their lines were.
    pub even: bool,
}

impl Size {
    /// Lines of this height in every font.
    pub fn of_line(line: f32) -> Self {
        Self { line, even: false }
    }
}

impl Face {
    /// The fonts that come with the engine.
    pub fn bundled() -> Arc<Self> {
        static FACE: OnceLock<Arc<Face>> = OnceLock::new();
        let load = |bytes| FontArc::try_from_slice(bytes).expect("bundled font");
        FACE.get_or_init(|| {
            Arc::new(Self::with(vec![
                load(epaint_default_fonts::UBUNTU_LIGHT),
                load(epaint_default_fonts::HACK_REGULAR),
                // Signs: roubles, arrows, check marks (fonts/LICENSE-symbols.txt).
                load(include_bytes!("../fonts/symbols.ttf")),
            ]))
        })
        .clone()
    }

    fn of(font: FontArc) -> Self {
        let others = Self::bundled();
        let others = others.fonts.iter().cloned();
        Self::with(std::iter::once(font).chain(others).collect())
    }

    fn with(fonts: Vec<FontArc>) -> Self {
        let line = |font: &FontArc| {
            let em = font.units_per_em().unwrap_or(1000.0).max(1.0);
            (font.height_unscaled() / em).clamp(0.1, 10.0)
        };
        Self {
            lines: fonts.iter().map(line).collect(),
            fonts,
        }
    }

    /// Letters of this size, as in Unity: the height of their square.
    pub fn of_letters(&self, size: f32) -> Size {
        Size {
            line: size * self.lines[0],
            even: true,
        }
    }

    /// The size of a line of one of the fonts.
    fn scale(&self, at: usize, size: Size) -> f32 {
        match size.even {
            true => size.line * self.lines[at] / self.lines[0],
            false => size.line,
        }
    }

    /// The font that has a letter, and its number there.
    pub fn pick(&self, character: char) -> (usize, GlyphId) {
        let found = self.fonts.iter().enumerate();
        let mut found = found.map(|(at, font)| (at, font.glyph_id(character)));
        let found = found.find(|(_, id)| id.0 != 0);
        found.unwrap_or_else(|| {
            let unseen = character.is_control()
                || character.is_whitespace()
                || matches!(character, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}');
            let mut lacking = held(&LACKING);
            if !unseen && lacking.1.len() < 1000 && lacking.1.insert(character) {
                lacking.0.push(character);
            }
            (0, GlyphId(0))
        })
    }

    pub fn font(&self, at: usize) -> &FontArc {
        &self.fonts[at]
    }

    pub fn ascent(&self, size: f32) -> f32 {
        self.fonts[0].as_scaled(PxScale::from(size)).ascent()
    }

    /// From one line to the next.
    pub fn line(&self, size: f32) -> f32 {
        let main = self.fonts[0].as_scaled(PxScale::from(size));
        // A hair more than whole is whole.
        (main.ascent() - main.descent() + main.line_gap() - 0.01).ceil()
    }

    /// The letters of one line, each with the number of its style.
    fn letters(&self, words: &[(char, u16)], styles: &[Style], size: Size, out: &mut Vec<Letter>) {
        let mut x = 0.0;
        let mut previous: Option<(GlyphId, u16)> = None;
        for &(character, style) in words {
            let own = &styles[usize::from(style)];
            let size = Size {
                line: size.line * own.size,
                ..size
            };
            let (at, id) = self.pick(character);
            let scale = self.scale(at, size);
            let font = self.fonts[at].as_scaled(PxScale::from(scale));
            if let Some((before, _)) = previous.filter(|own| at == 0 && own.1 == style) {
                x += font.kern(before, id);
            }
            previous = (at == 0).then_some((id, style));
            let bold = if own.bold { scale * BOLD } else { 0.0 };
            let advance = font.h_advance(id) + bold;
            out.push(Letter {
                character,
                x,
                advance,
                scale,
                style,
            });
            x += advance;
        }
    }

    /// The letters of a line without styles.
    pub fn plain(&self, text: &str, size: f32) -> Vec<Letter> {
        let words: Vec<(char, u16)> = text.chars().map(|own| (own, 0)).collect();
        let mut letters = Vec::with_capacity(words.len());
        self.letters(
            &words,
            &[Style::default()],
            Size::of_line(size),
            &mut letters,
        );
        letters
    }

    /// Width and line height of one line.
    pub fn measure(&self, text: &str, size: f32) -> [f32; 2] {
        [end_of(&self.plain(text, size)), self.line(size)]
    }
}

/// How much further apart the two strokes of a bold letter are, in sizes.
pub(crate) const BOLD: f32 = 0.035;

/// What a tag makes of the letters in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Style {
    pub bold: bool,
    pub italic: bool,
    pub color: Option<[f32; 4]>,
    /// Of the size of the text.
    pub size: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            color: None,
            size: 1.0,
        }
    }
}

/// A text without its tags, each letter with the number of its style.
#[derive(Debug, Clone, Default, PartialEq)]
struct Words {
    letters: Vec<(char, u16)>,
    styles: Vec<Style>,
}

/// Most different styles of a text; tags after that are shown.
const MAX_STYLES: usize = 1024;

fn color_of(value: &str) -> Option<[f32; 4]> {
    let value = value.trim_matches('"');
    let named = [
        ("red", [1.0, 0.0, 0.0]),
        ("green", [0.0, 0.5, 0.0]),
        ("lime", [0.0, 1.0, 0.0]),
        ("blue", [0.0, 0.0, 1.0]),
        ("yellow", [1.0, 0.92, 0.0]),
        ("orange", [1.0, 0.65, 0.0]),
        ("purple", [0.5, 0.0, 0.5]),
        ("cyan", [0.0, 1.0, 1.0]),
        ("magenta", [1.0, 0.0, 1.0]),
        ("white", [1.0; 3]),
        ("black", [0.0; 3]),
        ("grey", [0.5; 3]),
        ("gray", [0.5; 3]),
    ];
    if let Some((_, [r, g, b])) = named.iter().find(|own| own.0.eq_ignore_ascii_case(value)) {
        return Some([*r, *g, *b, 1.0]);
    }
    let hex = value.strip_prefix('#').filter(|hex| hex.is_ascii())?;
    let part = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
    let alpha = if hex.len() == 8 { part(6)? } else { 255 };
    matches!(hex.len(), 6 | 8).then_some(())?;
    Some([part(0)?, part(2)?, part(4)?, alpha].map(|part| f32::from(part) / 255.0))
}

impl Words {
    fn plain(text: &str) -> Self {
        Self {
            letters: text.chars().map(|own| (own, 0)).collect(),
            styles: vec![Style::default()],
        }
    }

    /// Tags that are closed change what is in them; everything else that
    /// looks like one is shown. `size` is that of the text.
    fn rich(text: &str, size: f32) -> Self {
        if !text.contains('<') {
            return Self::plain(text);
        }
        let mut out = Self {
            letters: Vec::with_capacity(text.len()),
            styles: vec![Style::default()],
        };
        // The tags that are open, with the style before them.
        let mut open: Vec<(&str, u16)> = Vec::new();
        let mut style = 0;
        let mut rest = text;
        while let Some(at) = rest.find('<') {
            out.letters
                .extend(rest[..at].chars().map(|own| (own, style)));
            rest = &rest[at..];
            let tag = rest[1..].find(['>', '<']).map(|end| &rest[1..end + 1]);
            let tag = tag.filter(|tag| rest[tag.len() + 1..].starts_with('>'));
            let known = tag.and_then(|tag| {
                if let Some(name) = tag.strip_prefix('/') {
                    let (_, before) = open.pop_if(|own| own.0 == name)?;
                    return Some(before);
                }
                let (name, value) = tag.split_once('=').unwrap_or((tag, ""));
                let mut own = out.styles[usize::from(style)];
                match name {
                    "b" => own.bold = true,
                    "i" => own.italic = true,
                    "color" => own.color = Some(color_of(value)?),
                    "size" => {
                        let wanted: f32 = value.trim_matches('"').parse().ok()?;
                        own.size = (wanted / size.max(0.1)).clamp(0.02, 50.0);
                    }
                    _ => return None,
                }
                let closing = format!("</{name}>");
                if out.styles.len() >= MAX_STYLES || !rest.contains(&closing) {
                    return None;
                }
                open.push((name, style));
                out.styles.push(own);
                Some(out.styles.len() as u16 - 1)
            });
            match (known, tag) {
                (Some(next), Some(tag)) => {
                    style = next;
                    rest = &rest[tag.len() + 2..];
                }
                _ => {
                    out.letters.push(('<', style));
                    rest = &rest[1..];
                }
            }
        }
        out.letters.extend(rest.chars().map(|own| (own, style)));
        out
    }

    fn of(text: &TextSettings, content: &str, typed: bool) -> Self {
        match text.rich_text && !typed {
            true => Self::rich(content, text.font_size),
            false => Self::plain(content),
        }
    }
}

fn end_of(letters: &[Letter]) -> f32 {
    letters.last().map_or(0.0, |last| last.x + last.advance)
}

/// A letter and how far from the left end of its line it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Letter {
    pub character: char,
    pub x: f32,
    pub advance: f32,
    /// The size of a line of its font.
    pub scale: f32,
    pub style: u16,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Line {
    /// Its first character in the whole text.
    pub first: usize,
    pub letters: Range<usize>,
    pub width: f32,
    /// Its left end in the rectangle of the text, its upper one from the
    /// first line on, how high it is and where its letters stand.
    pub x: f32,
    pub top: f32,
    pub height: f32,
    pub ascent: f32,
}

/// The Input Field a Text shows, as far as drawing it goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Typed {
    pub multi_line: bool,
    /// The caret and the selection, while it is typed into.
    pub caret: Option<(usize, usize, usize)>,
    pub off: bool,
}

impl Typed {
    pub fn without_caret(self) -> Self {
        Self {
            off: true,
            caret: self.caret.map(|(at, ..)| (at, at, at)),
            ..self
        }
    }
}

/// A text in lines, where they are in its rectangle.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Lines {
    /// The size of its lines.
    pub font: f32,
    pub top: f32,
    pub lines: Vec<Line>,
    pub letters: Vec<Letter>,
    pub styles: Vec<Style>,
    /// A word was cut in two.
    broken: bool,
}

impl Lines {
    /// The line a character place is on, and where it is there.
    pub fn place(&self, at: usize) -> Option<(usize, f32)> {
        let index = self.lines.iter().rposition(|line| line.first <= at)?;
        Some((index, self.along(index, at)))
    }

    /// Where a character place is, seen from this line.
    pub fn along(&self, index: usize, at: usize) -> f32 {
        let line = &self.lines[index];
        let own = &self.letters[line.letters.clone()];
        let letter = own.get(at.saturating_sub(line.first));
        line.x + letter.map_or(line.width, |letter| letter.x)
    }

    /// The character place nearest to a point.
    pub fn nearest(&self, [x, y]: [f32; 2]) -> usize {
        let below = |line: &&Line| y < self.top + line.top + line.height;
        let Some(line) = self.lines.iter().find(below).or(self.lines.last()) else {
            return 0;
        };
        let own = &self.letters[line.letters.clone()];
        let before = |letter: &&Letter| line.x + letter.x + letter.advance * 0.5 <= x;
        line.first + own.iter().take_while(before).count()
    }

    fn widest(&self) -> f32 {
        let widths = self.lines.iter().map(|line| line.width);
        widths.fold(0.0, f32::max)
    }

    pub fn high(&self) -> f32 {
        self.lines.iter().map(|line| line.height).sum()
    }
}

/// The lines of a text of this size within a width.
fn flow(face: &Face, words: &Words, size: Size, spacing: f32, width: Option<f32>) -> Lines {
    let mut out = Lines {
        font: size.line,
        styles: words.styles.clone(),
        ..Lines::default()
    };
    let mut first = 0;
    for paragraph in words.letters.split(|(letter, _)| *letter == '\n') {
        let begin = out.letters.len();
        face.letters(paragraph, &words.styles, size, &mut out.letters);
        let end = out.letters.len();
        let cut = |out: &mut Lines, letters: Range<usize>| {
            let own = &mut out.letters[letters.clone()];
            let from = own.first().map_or(0.0, |letter| letter.x);
            own.iter_mut().for_each(|letter| letter.x -= from);
            let sizes = own
                .iter()
                .map(|own| words.styles[usize::from(own.style)].size);
            let large = sizes.fold(f32::MIN, f32::max);
            let large = size.line * if own.is_empty() { 1.0 } else { large };
            out.lines.push(Line {
                first: first + letters.start - begin,
                width: end_of(own),
                letters,
                x: 0.0,
                top: 0.0,
                height: face.line(large) * spacing,
                ascent: face.ascent(large),
            });
        };
        let mut start = begin;
        let mut space = None;
        for at in begin..end {
            let letter = out.letters[at];
            let Some(width) = width else { break };
            if letter.character == ' ' {
                space = Some(at);
                continue;
            }
            // At the last space, or in the middle of a word that has a line
            // of its own.
            while at > start && letter.x + letter.advance - out.letters[start].x > width + HAIR {
                let (to, next) = match space.take().filter(|space| *space > start) {
                    Some(space) => (space, space + 1),
                    None => {
                        out.broken = true;
                        (at, at)
                    }
                };
                cut(&mut out, start..to);
                start = next;
            }
        }
        cut(&mut out, start..end);
        first += end - begin + 1;
    }
    let mut top = 0.0;
    for line in &mut out.lines {
        line.top = top;
        top += line.height;
    }
    out
}

fn size_of(face: &Face, text: &TextSettings, size: f32) -> Size {
    match text.line_sized {
        true => Size::of_line(size),
        false => face.of_letters(size),
    }
}

/// The width a text has without breaks, or its height in `width`.
fn preferred(face: &Face, text: &TextSettings, content: &str, width: Option<f32>) -> f32 {
    let wraps = text.horizontal_overflow == HorizontalOverflow::Wrap;
    let words = Words::of(text, content, false);
    let size = size_of(face, text, text.font_size);
    let lines = flow(
        face,
        &words,
        size,
        text.line_spacing,
        width.filter(|_| wraps),
    );
    match width {
        None => lines.widest(),
        Some(_) => lines.high(),
    }
}

/// The font size and lines a Text uses in its rectangle.
pub(crate) fn fit(face: &Face, text: &TextSettings, content: &str, size: [f32; 2]) -> Lines {
    let width = (text.horizontal_overflow == HorizontalOverflow::Wrap).then_some(size[0]);
    let words = Words::of(text, content, false);
    let lay = |size: Size| flow(face, &words, size, text.line_spacing, width);
    if !text.best_fit {
        return lay(size_of(face, text, text.font_size));
    }
    // Whole heights of lines, the largest that goes in.
    let (least, most) = (
        size_of(face, text, text.min_size),
        size_of(face, text, text.max_size),
    );
    let mut line = (most.line + HAIR).floor();
    while line > least.line {
        let lines = lay(Size { line, ..most });
        if !lines.broken && lines.high() <= size[1] && lines.widest() <= size[0] {
            return lines;
        }
        line -= 1.0;
    }
    lay(least)
}

/// The lines of a text where they are in its rectangle.
pub(crate) fn lines_of(
    face: &Face,
    [w, h]: [f32; 2],
    text: &TextSettings,
    content: &str,
    typed: Option<Typed>,
) -> Lines {
    // One line that is typed into goes on beyond the rectangle.
    let single = typed.is_some_and(|typed| !typed.multi_line);
    let mut out = if single {
        let size = if text.best_fit {
            let most = size_of(face, text, text.max_size);
            let least = size_of(face, text, text.min_size);
            Size {
                line: most.line.min(h.max(least.line)),
                ..most
            }
        } else {
            size_of(face, text, text.font_size)
        };
        flow(face, &Words::plain(content), size, text.line_spacing, None)
    } else if typed.is_some() {
        let plain = TextSettings {
            rich_text: false,
            text: String::new(),
            ..text.clone()
        };
        fit(face, &plain, content, [w, h])
    } else {
        fit(face, text, content, [w, h])
    };
    let caret = typed.and_then(|typed| typed.caret).map(|(at, ..)| at);
    let (horizontal, vertical) = text.alignment.split();
    for index in 0..out.lines.len() {
        let width = out.lines[index].width;
        out.lines[index].x = match horizontal {
            1 => (w - width) / 2.0,
            2 => w - width,
            _ => 0.0,
        };
        if single && width > w {
            // The end shows; while it is typed into, the caret does.
            out.lines[index].x = 0.0;
            let caret = out.along(index, caret.unwrap_or(0));
            out.lines[index].x = (w - 1.0 - caret).min(0.0);
        }
    }
    if text.vertical_overflow == VerticalOverflow::Truncate && !single {
        // The line with the caret stays in sight.
        let line = out.place(caret.unwrap_or(0)).map_or(0, |(line, _)| line);
        let ends = |line: &Line| line.top + line.height;
        let shown = |first: usize, last: usize, lines: &[Line]| {
            ends(&lines[last]) - lines[first].top <= h + HAIR
        };
        let mut skip = 0;
        while skip < line && !shown(skip, line, &out.lines) {
            skip += 1;
        }
        let from = out.lines.get(skip).map_or(0.0, |line| line.top);
        out.lines.drain(..skip);
        out.lines.retain(|line| ends(line) - from <= h + HAIR);
        out.lines.iter_mut().for_each(|line| line.top -= from);
    }
    let total = out.high();
    out.top = match vertical {
        1 => (h - total) / 2.0,
        2 => h - total,
        _ => 0.0,
    };
    out
}

enum Entry {
    Reading(Job<FontArc>),
    Ready(Arc<Face>),
    /// Why it could not be read; the bundled one stands in.
    Failed(String),
}

/// The fonts and the sizes of the pictures of a project, for everybody who
/// lays out or draws its interface.
pub(crate) struct Book {
    root: PathBuf,
    fonts: Mutex<BTreeMap<String, Entry>>,
    pictures: Mutex<BTreeMap<String, Option<[u32; 2]>>>,
    /// Another number whenever a font came.
    stamp: AtomicU64,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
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

impl Book {
    /// The one of a project folder: read once, whoever asks.
    pub fn of(root: &Path) -> Arc<Self> {
        static BOOKS: Mutex<Vec<Weak<Book>>> = Mutex::new(Vec::new());
        let mut books = held(&BOOKS);
        books.retain(|book| book.strong_count() > 0);
        let known = books.iter().filter_map(Weak::upgrade);
        if let Some(book) = known.into_iter().find(|book| book.root == root) {
            return book;
        }
        let book = Arc::new(Self {
            root: root.to_path_buf(),
            fonts: Mutex::default(),
            pictures: Mutex::default(),
            stamp: AtomicU64::new(1),
        });
        books.push(Arc::downgrade(&book));
        book
    }

    /// A font by its path (empty: the bundled one); None while it is read,
    /// unless it is waited for.
    pub fn face(&self, path: &str, wait: bool) -> Option<Arc<Face>> {
        if path.is_empty() {
            return Some(Face::bundled());
        }
        let mut fonts = held(&self.fonts);
        let entry = fonts.entry(path.to_owned()).or_insert_with(|| {
            let (root, name) = (self.root.clone(), path.to_owned());
            Entry::Reading(Job::start(move || read_font(&root, &name)))
        });
        if let Entry::Reading(job) = entry {
            if wait {
                job.settle();
            }
            if let Some(done) = job.take() {
                *entry = match done {
                    Ok(font) => Entry::Ready(Arc::new(Face::of(font))),
                    Err(error) => Entry::Failed(error.0),
                };
                self.stamp.fetch_add(1, Ordering::Relaxed);
            }
        }
        match entry {
            Entry::Reading(_) => None,
            Entry::Ready(face) => Some(face.clone()),
            Entry::Failed(_) => Some(Face::bundled()),
        }
    }

    /// Why a font could not be read.
    pub fn error(&self, path: &str) -> Option<String> {
        match held(&self.fonts).get(path)? {
            Entry::Failed(error) => Some(error.clone()),
            _ => None,
        }
    }

    pub fn stamp(&self) -> u64 {
        self.stamp.load(Ordering::Relaxed)
    }

    /// The pixels of a picture, from the beginning of its file.
    pub fn picture(&self, path: &str) -> Option<[u32; 2]> {
        if let Some(known) = held(&self.pictures).get(path) {
            return *known;
        }
        let file = axiom_assets::resolve_file(&self.root, Path::new(path));
        let size = file.and_then(|file| axiom_assets::picture_size(&file)).ok();
        held(&self.pictures).insert(path.to_owned(), size);
        size
    }
}

/// What was asked of a text, and the answers.
struct Known {
    content: String,
    settings: TextSettings,
    stamp: u64,
    width: Option<f32>,
    /// In which width, and the height there.
    height: Option<(f32, f32)>,
}

/// Sizes of texts and pictures that were worked out, kept between layouts.
#[derive(Default)]
pub(crate) struct Measured {
    texts: BTreeMap<u32, Known>,
    /// Texts the last layout asked for.
    asked: BTreeSet<u32>,
    /// Pictures it asked for, and what about them it knew.
    pictures: BTreeMap<u32, (String, ImageType, [f32; 4], f32)>,
}

fn picture_shape(image: &ImageSettings) -> (String, ImageType, [f32; 4], f32) {
    let own = image.sprite.clone();
    (own, image.image_type, image.border, image.pixels_per_unit)
}

impl Measured {
    pub fn begin(&mut self) {
        self.asked.clear();
        self.pictures.clear();
    }

    pub fn any(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Take in fonts of the texts that were read meanwhile.
    pub fn waits(&self, components: &UiComponents, book: &Book) {
        let texts = self
            .asked
            .iter()
            .filter_map(|node| components.texts.get(node));
        let fonts: BTreeSet<&str> = texts.map(|text| text.font.as_str()).collect();
        for font in fonts {
            book.face(font, false);
        }
    }

    /// Whether a text that places something is another one now.
    pub fn changed(&self, components: &UiComponents, widgets: &WidgetRuntime) -> bool {
        let pictures = self.pictures.iter().any(|(node, known)| {
            let image = components.images.get(node);
            image.is_none_or(|image| {
                (&image.sprite, image.image_type) != (&known.0, known.1)
                    || (image.border, image.pixels_per_unit) != (known.2, known.3)
            })
        });
        if self.asked.is_empty() || pictures {
            return pictures;
        }
        let said = widgets.said(components);
        self.asked.iter().any(|node| {
            let (Some(known), Some(text)) = (self.texts.get(node), components.texts.get(node))
            else {
                return true;
            };
            !same_shape(&known.settings, text) || said.get(*node) != Some(&known.content)
        })
    }
}

/// Whether two texts have their letters at the same places when they say the
/// same.
pub(crate) fn same_shape(a: &TextSettings, b: &TextSettings) -> bool {
    let TextSettings {
        text: _,
        font,
        font_size,
        color: _,
        alignment,
        line_spacing,
        horizontal_overflow,
        vertical_overflow,
        best_fit,
        min_size,
        max_size,
        raycast_target: _,
        rich_text,
        line_sized,
    } = a;
    *font_size == b.font_size
        && *alignment == b.alignment
        && *line_spacing == b.line_spacing
        && *horizontal_overflow == b.horizontal_overflow
        && *vertical_overflow == b.vertical_overflow
        && *best_fit == b.best_fit
        && *min_size == b.min_size
        && *max_size == b.max_size
        && *rich_text == b.rich_text
        && *line_sized == b.line_sized
        && *font == b.font
}

/// The texts and pictures of an interface, for its layout.
pub(crate) struct Contents<'a> {
    pub book: &'a Book,
    pub components: &'a UiComponents,
    pub said: Said<'a>,
    pub measured: &'a RefCell<Measured>,
    /// Whether fonts are waited for: before the first picture.
    pub wait: bool,
}

impl Sizes for Contents<'_> {
    fn preferred(&self, node: u32, axis: usize, width: f32) -> f32 {
        if let Some(image) = self.components.images.get(&node) {
            let mut measured = self.measured.borrow_mut();
            let known = measured.pictures.entry(node);
            known.or_insert_with(|| picture_shape(image));
            let unit = 100.0 / image.pixels_per_unit.max(0.01);
            let [left, right, top, bottom] = image.border;
            return match image.image_type {
                _ if image.sprite.is_empty() => 0.0,
                ImageType::Simple | ImageType::Filled => {
                    let size = self.book.picture(&image.sprite);
                    size.map_or(0.0, |size| size[axis] as f32 * unit)
                }
                // Those that stretch need no more than their edges.
                ImageType::Sliced | ImageType::Tiled => [left + right, top + bottom][axis] * unit,
            };
        }
        let Some(text) = self.components.texts.get(&node) else {
            return 0.0;
        };
        let content = self.said.get(node).unwrap_or_default();
        let mut measured = self.measured.borrow_mut();
        measured.asked.insert(node);
        let face = self.book.face(&text.font, self.wait);
        let face = face.unwrap_or_else(Face::bundled);
        let stamp = self.book.stamp();
        let known = measured.texts.get(&node);
        if !known.is_some_and(|known| {
            known.stamp == stamp && known.content == content && same_shape(&known.settings, text)
        }) {
            let settings = TextSettings {
                text: String::new(),
                ..text.clone()
            };
            let known = Known {
                content: content.to_owned(),
                settings,
                stamp,
                width: None,
                height: None,
            };
            measured.texts.insert(node, known);
        }
        let Some(known) = measured.texts.get_mut(&node) else {
            return 0.0;
        };
        if axis == 0 {
            return *(known.width)
                .get_or_insert_with(|| preferred(&face, text, &known.content, None));
        }
        match known.height {
            Some((at, height)) if at == width => height,
            _ => {
                let height = preferred(&face, text, &known.content, Some(width));
                known.height = Some((width, height));
                height
            }
        }
    }
}

/// Sizes of old files, which are those of whole lines, as sizes of letters:
/// the texts look as they did.
pub fn renew(root: &Path, components: &mut UiComponents) {
    let old = |text: &&mut TextSettings| text.line_sized;
    for text in components.texts.values_mut().filter(old) {
        let face = Book::of(root).face(&text.font, true);
        let line = face.map_or(1.0, |face| face.lines[0]);
        for size in [&mut text.font_size, &mut text.min_size, &mut text.max_size] {
            *size = (*size / line * 1000.0).round() / 1000.0;
        }
        text.line_sized = false;
    }
}

/// Lay out an interface that is not running, with its texts and pictures.
pub fn layout_of(
    root: &Path,
    components: &UiComponents,
    nodes: &[crate::ui::UiNode],
    screen: [f32; 2],
) -> crate::ui::UiLayout {
    let widgets = WidgetRuntime::new(components);
    let hidden = widgets.hidden(components);
    let nodes: Vec<crate::ui::UiNode> = (nodes.iter())
        .map(|node| crate::ui::UiNode {
            alive: node.alive && !hidden.contains(&node.node),
            ..*node
        })
        .collect();
    let driven = widgets.drive(components);
    let measured = RefCell::default();
    let contents = Contents {
        book: &Book::of(root),
        components,
        said: widgets.said(components),
        measured: &measured,
        wait: true,
    };
    crate::ui::layout_placed(&driven, &nodes, screen, &BTreeMap::new(), &contents)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{layout_placed, UiNode};
    use crate::ui_widgets::TextAnchor;
    use serde_json::json;

    fn told(lines: &Lines) -> Vec<String> {
        let own = |line: &Line| lines.letters[line.letters.clone()].iter();
        let lines = lines.lines.iter();
        lines
            .map(|line| own(line).map(|letter| letter.character).collect())
            .collect()
    }

    #[test]
    fn texts_fit_wrap_and_truncate() {
        let face = Face::bundled();
        let mut text = TextSettings {
            font_size: 20.0,
            ..Default::default()
        };
        let lines = fit(&face, &text, "one two three four five", [80.0, 200.0]);
        assert!(lines.lines.len() >= 3, "{lines:?}");
        assert_eq!(told(&lines).join(" "), "one two three four five");
        text.horizontal_overflow = HorizontalOverflow::Overflow;
        let one = fit(&face, &text, "one two three", [10.0, 200.0]);
        assert_eq!(one.lines.len(), 1);
        text.best_fit = true;
        text.max_size = 60.0;
        text.min_size = 8.0;
        let font = fit(&face, &text, "Hello", [60.0, 100.0]).font;
        assert!((8.0..60.0).contains(&font), "{font}");
        assert_eq!(TextAnchor::LowerRight.split(), (2, 2));
        assert_eq!(TextAnchor::MiddleCenter.split(), (1, 1));
    }

    /// The size is that of the letters, as in Unity, and old sizes look as
    /// they did.
    #[test]
    fn sizes_are_those_of_letters() {
        let face = Face::bundled();
        assert!((face.of_letters(100.0).line - 112.1).abs() < 0.1);
        let of = |text: &TextSettings| {
            let lines = fit(&face, text, "Size of a text", [900.0, 100.0]);
            (lines.lines[0].width, lines.lines[0].height)
        };
        let mut ui = UiComponents::default();
        for best_fit in [false, true] {
            let old = TextSettings {
                font_size: 24.0,
                max_size: 33.0,
                best_fit,
                line_sized: true,
                horizontal_overflow: HorizontalOverflow::Overflow,
                ..Default::default()
            };
            let was = of(&old);
            ui.texts.insert(1, old);
            renew(Path::new("."), &mut ui);
            let new = &ui.texts[&1];
            assert!(!new.line_sized && (new.font_size - 21.41).abs() < 0.01);
            assert_eq!(of(new).1, was.1);
            assert!((of(new).0 - was.0).abs() < 0.1, "{:?} {was:?}", of(new));
        }
    }

    #[test]
    fn long_words_are_cut_by_letters() {
        let face = Face::bundled();
        let mut text = TextSettings {
            font_size: 20.0,
            ..Default::default()
        };
        let content = "a verylongwordwithoutanyspaces end";
        let lines = fit(&face, &text, content, [70.0, 500.0]);
        assert!(lines.lines.len() >= 4, "{:?}", told(&lines));
        assert!(lines.lines.iter().all(|line| line.width <= 70.1));
        let all = told(&lines).concat().replace(' ', "");
        assert_eq!(all, "averylongwordwithoutanyspacesend");
        assert_eq!(told(&lines)[0], "a");
        // Narrower than a letter: one in each line, for ever is no way.
        assert_eq!(fit(&face, &text, "abc", [1.0, 500.0]).lines.len(), 3);
        // A text that finds its size does not cut words for a larger one.
        (text.best_fit, text.min_size, text.max_size) = (true, 5.0, 60.0);
        let lines = fit(&face, &text, "wide words", [80.0, 500.0]);
        assert_eq!(told(&lines), ["wide", "words"]);
    }

    #[test]
    fn tags_change_what_is_in_them() {
        let words = Words::rich(
            "a<b>b<i>c</i></b><color=#ff000080>d</color><size=40>e</size>",
            20.0,
        );
        let text: String = words.letters.iter().map(|own| own.0).collect();
        assert_eq!(text, "abcde");
        let style = |at: usize| words.styles[usize::from(words.letters[at].1)];
        assert_eq!(style(0), Style::default());
        assert!(style(1).bold && !style(1).italic && style(2).bold && style(2).italic);
        assert_eq!(style(3).color, Some([1.0, 0.0, 0.0, 128.0 / 255.0]));
        assert_eq!((style(3).bold, style(4).size), (false, 2.0));
        // What is no tag, or is never closed, is a text.
        for plain in [
            "1 < 2 > 1",
            "<b>",
            "<u>x</u>",
            "</b>",
            "<color=no>x</color>",
            "a<",
            "<b<i>",
        ] {
            let words = Words::rich(plain, 20.0);
            let text: String = words.letters.iter().map(|own| own.0).collect();
            assert_eq!(text, plain);
        }
        let face = Face::bundled();
        let mut text = TextSettings {
            font_size: 20.0,
            ..Default::default()
        };
        let lines = fit(&face, &text, "one\n<size=40>two</size> x", [900.0, 500.0]);
        let [one, two] = &lines.lines[..] else {
            panic!("two lines")
        };
        assert!(two.height > one.height * 1.8 && two.top == one.height);
        let wide = |content: &str| fit(&face, &text, content, [900.0, 500.0]).lines[0].width;
        assert!(wide("<b>mmm</b>") > wide("mmm"));
        let shown = wide("<b>");
        text.rich_text = false;
        assert!(
            shown > 0.0 && fit(&face, &text, "<b>m</b>", [900.0, 500.0]).lines[0].width > shown
        );
    }

    #[test]
    fn signs_are_there_and_what_is_lacking_is_told_once() {
        let face = Face::bundled();
        for sign in "₽✓✔→★€▼".chars() {
            assert_ne!(face.pick(sign).1 .0, 0, "{sign}");
        }
        let _ = face.pick('\u{a840}');
        let told = take_lacking().unwrap();
        assert!(told.contains('\u{a840}'), "{told}");
        let _ = (
            face.pick('\u{a840}'),
            face.pick('\u{fe0f}'),
            face.pick('\t'),
        );
        assert!(take_lacking().is_none_or(|told| !told.contains('\u{a840}')));
    }

    /// Every place is found again where it is drawn.
    #[test]
    fn places_of_letters_go_there_and_back() {
        let face = Face::bundled();
        let text = TextSettings {
            alignment: TextAnchor::MiddleCenter,
            font_size: 20.0,
            ..Default::default()
        };
        let content = "one two three\n\nfour";
        let lines = lines_of(&face, [90.0, 300.0], &text, content, None);
        assert!(lines.lines.len() >= 4);
        for (at, character) in content.chars().enumerate() {
            let (line, x) = lines.place(at).unwrap();
            let own = &lines.lines[line];
            let y = lines.top + own.top + own.height * 0.5;
            assert_eq!(lines.nearest([x + 0.1, y]), at, "{character:?}");
        }
        let end = content.chars().count();
        let (line, x) = lines.place(end).unwrap();
        let own = &lines.lines[line];
        let y = lines.top + own.top + own.height * 0.5;
        assert_eq!(lines.nearest([x + 50.0, y]), end);
    }

    fn components(value: serde_json::Value) -> UiComponents {
        serde_json::from_value(value).unwrap()
    }

    fn nodes(parents: &[Option<u32>]) -> Vec<UiNode> {
        let nodes = parents.iter().enumerate();
        nodes
            .map(|(at, parent)| UiNode {
                node: at as u32 + 1,
                parent: *parent,
                alive: true,
            })
            .collect()
    }

    #[test]
    fn texts_and_pictures_are_as_large_as_what_they_show() {
        let root = std::env::temp_dir().join(format!("axiom-ui-text-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let mut picture = b"P6 40 20 255\n".to_vec();
        picture.resize(picture.len() + 40 * 20 * 3, 255);
        std::fs::write(root.join("icon.png"), picture).unwrap();
        let fitter = json!({"horizontal": "preferred_size", "vertical": "preferred_size"});
        let words = "a caption of several words";
        let mut ui = components(json!({
            "canvases": {"1": {}},
            "rect_transforms": {
                "2": {"size_delta": [10, 10]}, "4": {"size_delta": [120, 10]},
                "5": {"size_delta": [10, 10]}
            },
            // A text by itself; a row of a picture and a text; a text that
            // only grows down; a picture.
            "texts": {"2": {"text": words, "font_size": 24}, "4": {"text": words, "font_size": 24},
                "7": {"text": "Play", "font_size": 24}},
            "content_fitters": {"2": fitter, "3": fitter, "5": fitter,
                "4": {"vertical": "preferred_size"}},
            "horizontal_groups": {"3": {"spacing": 5, "padding": [3, 3, 2, 2],
                "control_child_size": [true, true],
                "child_force_expand": [false, false]}},
            "images": {"5": {"sprite": "icon.png"}, "6": {"sprite": "icon.png"}}
        }));
        let top = Some(1);
        let tree = nodes(&[None, top, top, top, top, Some(3), Some(3)]);
        let size = |ui: &UiComponents, node: u32| {
            layout_of(&root, ui, &tree, [800.0, 600.0]).rects[&node].size
        };
        let face = Face::bundled();
        let letters = face.of_letters(24.0).line;
        let [wide, line] = face.measure(words, letters);
        assert_eq!(size(&ui, 2), [wide, line]);
        assert_eq!(size(&ui, 5), [40.0, 20.0]);
        let play = face.measure("Play", letters)[0];
        assert_eq!(size(&ui, 3), [40.0 + play + 11.0, line + 4.0]);
        assert_eq!(size(&ui, 7)[0], play);
        let [w, h] = size(&ui, 4);
        assert!(w == 120.0 && h >= line * 3.0, "{w} {h}");
        // A Layout Element says otherwise, and a file that is not there is 0.
        ui.layout_elements =
            components(json!({"layout_elements": {"6": {"preferred_width": 7}}})).layout_elements;
        ui.images.get_mut(&5).unwrap().sprite = "none.png".into();
        assert_eq!(size(&ui, 3)[0], 7.0 + play + 11.0);
        assert_eq!(size(&ui, 5), [0.0, 0.0]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A font that comes later makes for another size.
    #[test]
    fn a_font_that_came_is_told() {
        let root = std::env::temp_dir().join(format!("axiom-ui-book-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.ttf"), epaint_default_fonts::HACK_REGULAR).unwrap();
        std::fs::write(root.join("b.ttf"), b"nothing").unwrap();
        let ui = components(json!({
            "canvases": {"1": {}},
            "texts": {"2": {"text": "iii", "font": "a.ttf"}},
            "content_fitters": {"2": {"horizontal": "preferred_size"}}
        }));
        let widgets = WidgetRuntime::new(&ui);
        let book = Book::of(&root);
        assert!(Arc::ptr_eq(&book, &Book::of(&root)));
        let measured = RefCell::default();
        let width = |wait: bool| {
            let contents = Contents {
                book: &book,
                components: &ui,
                said: widgets.said(&ui),
                measured: &measured,
                wait,
            };
            let tree = nodes(&[None, Some(1)]);
            let layout = layout_placed(&ui, &tree, [800.0, 600.0], &BTreeMap::new(), &contents);
            layout.rects[&2].size[0]
        };
        let face = Face::bundled();
        let own = face.measure("iii", face.of_letters(14.0).line)[0];
        let first = width(false);
        let stamp = book.stamp();
        let last = width(true);
        assert!(last > own * 1.5, "{last} {own}");
        assert!(first == last || (first == own && book.stamp() > stamp));
        assert!(!measured.borrow().changed(&ui, &widgets));
        let mut other = ui.clone();
        other.texts.get_mut(&2).unwrap().color = [1.0; 4];
        assert!(!measured.borrow().changed(&other, &widgets));
        other.texts.get_mut(&2).unwrap().text = "ii".into();
        assert!(measured.borrow().changed(&other, &widgets));
        assert!(book.face("b.ttf", true).is_some());
        assert!(book.error("b.ttf").unwrap().contains("font"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
