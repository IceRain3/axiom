//! Typing into Input Fields: the caret, the selection and the clipboard,
//! and moving from control to control with keys or a gamepad. Places are
//! counted in characters. Where a letter is on the screen only painters
//! know: they answer [`CaretRequest`].
use crate::ui::{UiComponents, UiLayout};
use crate::ui_widgets::{selectable, WidgetRuntime};

/// What a key does to the text of the focused field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextEdit {
    /// Typed or pasted text takes the place of the selection.
    Insert(String),
    Backspace,
    Delete,
    /// A step of a letter, or (`word`) of a word; `select` keeps the other
    /// end of the selection where it is.
    Left {
        word: bool,
        select: bool,
    },
    Right {
        word: bool,
        select: bool,
    },
    /// To the start or the end of the line.
    Home {
        select: bool,
    },
    End {
        select: bool,
    },
    Up {
        select: bool,
    },
    Down {
        select: bool,
    },
    SelectAll,
    /// The selection goes to [`WidgetRuntime::take_copied`].
    Copy,
    Cut,
    /// Back to the text before the last change, and forth again.
    Undo,
    Redo,
    /// Enter: a new line in a field of several, else the end of typing.
    Submit,
}

/// The caret has to go where the pointer is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretRequest {
    pub node: u32,
    /// Screen pixels.
    pub point: [f32; 2],
    pub select: bool,
}

/// A field that is typed into.
#[derive(Debug, Clone, Default)]
pub struct Caret {
    /// Where letters go, and the other end of the selection.
    pub at: usize,
    pub from: usize,
    /// Seconds since something happened to it: it blinks.
    pub(crate) rest: f32,
    pub(crate) off: bool,
    past: Past,
}

/// Most changes of a field that can be taken back.
const CHANGES: usize = 128;

/// The texts a field had while it was typed into, with their carets.
#[derive(Debug, Clone, Default)]
struct Past {
    undo: Vec<(String, usize, usize)>,
    redo: Vec<(String, usize, usize)>,
    /// Where the next letter goes that belongs to the last change.
    typing: Option<usize>,
}

/// What is drawn of it; the clock is not.
impl PartialEq for Caret {
    fn eq(&self, other: &Self) -> bool {
        (self.at, self.from, self.off) == (other.at, other.from, other.off)
    }
}

impl Caret {
    /// The selected characters.
    pub fn selection(&self) -> std::ops::Range<usize> {
        self.at.min(self.from)..self.at.max(self.from)
    }

    fn put(&mut self, at: usize, select: bool) {
        self.at = at;
        if !select {
            self.from = at;
        }
        (self.rest, self.off) = (0.0, false);
    }
}

fn word_left(text: &[char], mut at: usize) -> usize {
    while at > 0 && !text[at - 1].is_alphanumeric() {
        at -= 1;
    }
    while at > 0 && text[at - 1].is_alphanumeric() {
        at -= 1;
    }
    at
}

fn word_right(text: &[char], mut at: usize) -> usize {
    while at < text.len() && !text[at].is_alphanumeric() {
        at += 1;
    }
    while at < text.len() && text[at].is_alphanumeric() {
        at += 1;
    }
    at
}

fn line_start(text: &[char], at: usize) -> usize {
    text[..at]
        .iter()
        .rposition(|letter| *letter == '\n')
        .map_or(0, |line| line + 1)
}

fn line_end(text: &[char], at: usize) -> usize {
    text[at..]
        .iter()
        .position(|letter| *letter == '\n')
        .map_or(text.len(), |line| at + line)
}

impl WidgetRuntime {
    /// The caret of the focused field, within its text.
    pub fn caret(&self) -> Option<(u32, &Caret)> {
        self.focused.map(|node| (node, &self.caret))
    }

    /// Start typing into a field: all of its text is selected, as Unity
    /// does, unless the pointer says where.
    pub(crate) fn focus(&mut self, components: &UiComponents, node: u32) {
        if self.focused == Some(node) {
            return;
        }
        self.focused = Some(node);
        // One that joined the running game has its first text in the settings.
        let own = components.input_fields.get(&node);
        let text = self
            .inputs
            .entry(node)
            .or_insert_with(|| own.map(|field| field.text.clone()).unwrap_or_default());
        let length = text.chars().count();
        self.caret = Caret::default();
        self.caret.put(0, false);
        self.caret.put(length, true);
    }

    /// Put the caret at a character ([`CaretRequest`]).
    pub fn place_caret(&mut self, at: usize, select: bool) {
        let Some(text) = self.focused.and_then(|node| self.inputs.get(&node)) else {
            return;
        };
        let at = at.min(text.chars().count());
        self.caret.put(at, select);
    }

    pub fn take_caret_request(&mut self) -> Option<CaretRequest> {
        self.caret_request.take()
    }

    /// What was copied or cut since the last call, for the clipboard.
    pub fn take_copied(&mut self) -> Option<String> {
        self.copied.take()
    }

    /// Let the caret blink. A field that is gone is not typed into.
    pub(crate) fn blink(&mut self, components: &UiComponents, dt: f32) {
        let Some(node) = self.focused else {
            return;
        };
        if !components.input_fields.contains_key(&node) {
            self.focused = None;
            return;
        }
        self.caret.rest += dt;
        self.caret.off = self.caret.rest % 1.06 > 0.53;
    }

    /// Remember a text before it changes; letters typed one after another are
    /// one change.
    fn remember(&mut self, text: &[char], new: &str, range: &std::ops::Range<usize>) {
        let caret = &mut self.caret;
        let mut letters = new.chars();
        let letter = letters.next().filter(|_| letters.next().is_none());
        let letter = letter.filter(|letter| !letter.is_whitespace() && range.is_empty());
        let goes_on = letter.is_some() && caret.past.typing == Some(range.start);
        caret.past.typing = letter.map(|_| range.start + 1);
        caret.past.redo.clear();
        if !goes_on {
            if caret.past.undo.len() >= CHANGES {
                caret.past.undo.remove(0);
            }
            let text = text.iter().collect();
            caret.past.undo.push((text, caret.at, caret.from));
        }
    }

    /// Another text of the past.
    fn go_back(&mut self, components: &UiComponents, node: u32, text: &[char], back: bool) {
        let past = &mut self.caret.past;
        let (from, to) = match back {
            true => (&mut past.undo, &mut past.redo),
            false => (&mut past.redo, &mut past.undo),
        };
        let Some((old, at, start)) = from.pop() else {
            return;
        };
        to.push((text.iter().collect(), self.caret.at, self.caret.from));
        past.typing = None;
        self.set_input(components, node, &old);
        self.caret.put(start, false);
        self.caret.put(at, true);
    }

    /// Do what a key does in the focused field.
    pub fn edit(&mut self, components: &UiComponents, edit: &TextEdit) {
        let Some(node) = self.focused else {
            return;
        };
        let Some(field) = components.input_fields.get(&node) else {
            return;
        };
        let text: Vec<char> = self
            .inputs
            .get(&node)
            .map(|text| text.chars().collect())
            .unwrap_or_default();
        self.caret.at = self.caret.at.min(text.len());
        self.caret.from = self.caret.from.min(text.len());
        let (at, chosen) = (self.caret.at, self.caret.selection());
        // With a selection a plain arrow goes to its end.
        let step = |caret: &mut Caret, to: usize, end: usize, word: bool, select: bool| {
            let to = if select || word || chosen.is_empty() {
                to
            } else {
                end
            };
            caret.put(to, select);
        };
        match edit {
            TextEdit::Left { word, select } => {
                let to = if *word {
                    word_left(&text, at)
                } else {
                    at.saturating_sub(1)
                };
                step(&mut self.caret, to, chosen.start, *word, *select);
            }
            TextEdit::Right { word, select } => {
                let to = if *word {
                    word_right(&text, at)
                } else {
                    (at + 1).min(text.len())
                };
                step(&mut self.caret, to, chosen.end, *word, *select);
            }
            TextEdit::Home { select } => self.caret.put(line_start(&text, at), *select),
            TextEdit::End { select } => self.caret.put(line_end(&text, at), *select),
            TextEdit::Up { select } => {
                let start = line_start(&text, at);
                let to = if start == 0 {
                    0
                } else {
                    let above = line_start(&text, start - 1);
                    (above + at - start).min(start - 1)
                };
                self.caret.put(to, *select);
            }
            TextEdit::Down { select } => {
                let end = line_end(&text, at);
                let to = if end == text.len() {
                    end
                } else {
                    let column = at - line_start(&text, at);
                    (end + 1 + column).min(line_end(&text, end + 1))
                };
                self.caret.put(to, *select);
            }
            TextEdit::SelectAll => {
                self.caret.put(0, false);
                self.caret.put(text.len(), true);
            }
            TextEdit::Copy | TextEdit::Cut => {
                // A password stays where it is.
                if chosen.is_empty() || field.content_type.hidden() {
                    return;
                }
                self.copied = Some(text[chosen.clone()].iter().collect());
                if *edit == TextEdit::Cut {
                    self.replace(components, node, &text, chosen, "");
                }
            }
            TextEdit::Undo => self.go_back(components, node, &text, true),
            TextEdit::Redo => self.go_back(components, node, &text, false),
            TextEdit::Insert(new) => self.replace(components, node, &text, chosen, new),
            TextEdit::Backspace => {
                let range = if chosen.is_empty() {
                    at.saturating_sub(1)..at
                } else {
                    chosen
                };
                self.replace(components, node, &text, range, "");
            }
            TextEdit::Delete => {
                let range = if chosen.is_empty() {
                    at..(at + 1).min(text.len())
                } else {
                    chosen
                };
                self.replace(components, node, &text, range, "");
            }
            TextEdit::Submit => {
                if field.multi_line {
                    self.replace(components, node, &text, chosen, "\n");
                } else {
                    self.end_edit(components);
                }
            }
        }
    }

    /// `new` in place of some characters, as far as the field takes it.
    fn replace(
        &mut self,
        components: &UiComponents,
        node: u32,
        text: &[char],
        range: std::ops::Range<usize>,
        new: &str,
    ) {
        let Some(field) = components.input_fields.get(&node) else {
            return;
        };
        let after: String = text[range.end..].iter().collect();
        let mut whole: String = text[..range.start].iter().collect();
        let mut count = range.start;
        let rest = text.len() - range.end;
        for letter in new.chars().take(16_384) {
            let most = field.character_limit as usize;
            if most > 0 && count + rest >= most {
                break;
            }
            let line = letter == '\n' && field.multi_line;
            // Only one point, wherever it is.
            let second = letter == '.' && after.contains('.') && {
                use crate::ui_widgets::ContentType::DecimalNumber;
                field.content_type == DecimalNumber
            };
            if line || (!second && field.content_type.accepts(&whole, letter)) {
                whole.push(letter);
                count += 1;
            }
        }
        whole.push_str(&after);
        if !whole.chars().eq(text.iter().copied()) {
            self.remember(text, new, &range);
        }
        self.set_input(components, node, &whole);
        self.caret.put(count, false);
    }

    /// The control to go to from `node` in a direction (right and up are
    /// positive): the nearest that can be used, as Unity's automatic
    /// navigation finds it.
    pub fn next_control(
        &self,
        components: &UiComponents,
        layout: &UiLayout,
        node: u32,
        direction: [i8; 2],
    ) -> Option<u32> {
        let middle = |node: u32| -> Option<([f32; 2], [f32; 2])> {
            let [x, y, w, h] = layout.rects.get(&node)?.screen_bounds()?;
            Some(([x + w * 0.5, y + h * 0.5], [w, h]))
        };
        let (from, size) = middle(node)?;
        // Screen y runs down.
        let direction = [f32::from(direction[0]), -f32::from(direction[1])];
        // From the middle of the side it leaves by.
        let from = [
            from[0] + direction[0] * size[0] * 0.5,
            from[1] + direction[1] * size[1] * 0.5,
        ];
        let mut best: Option<(f32, u32)> = None;
        for (&other, rect) in &layout.rects {
            let usable = rect.interactable
                && selectable(components, other).is_some_and(|control| control.interactable);
            if other == node || !usable {
                continue;
            }
            let Some((to, _)) = middle(other) else {
                continue;
            };
            let way = [to[0] - from[0], to[1] - from[1]];
            let along = way[0] * direction[0] + way[1] * direction[1];
            if along <= 0.0 {
                continue;
            }
            // Near ones and those straight ahead are better.
            let score = along / (way[0] * way[0] + way[1] * way[1]).max(1e-6);
            if best.is_none_or(|(most, _)| score > most) {
                best = Some((score, other));
            }
        }
        best.map(|(_, node)| node)
    }

    /// Whether a control uses a move itself: a slider along its axis, an
    /// open list up and down.
    pub(crate) fn nudge(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        node: u32,
        direction: [i8; 2],
    ) -> bool {
        if self.open_dropdown == Some(node) {
            if let (Some(dropdown), [0, up]) = (components.dropdowns.get(&node), direction) {
                let now = self.dropdowns.get(&node).copied().unwrap_or(dropdown.value);
                let last = dropdown.options.len().saturating_sub(1) as u32;
                let to = if up > 0 {
                    now.saturating_sub(1)
                } else {
                    (now + 1).min(last)
                };
                self.set_dropdown(components, node, to);
                self.show_chosen(components, layout);
            }
            return true;
        }
        let along = |bar: crate::ui_widgets::Direction| {
            let step = f32::from(if bar.vertical() {
                direction[1]
            } else {
                direction[0]
            });
            if bar.reversed() {
                -step
            } else {
                step
            }
        };
        if let Some(slider) = components.sliders.get(&node) {
            let step = along(slider.direction);
            if step != 0.0 {
                let now = self.sliders.get(&node).copied().unwrap_or(slider.value);
                let size = if slider.whole_numbers {
                    1.0
                } else {
                    (slider.max_value - slider.min_value) * 0.1
                };
                self.set_slider(components, node, now + step * size);
                return true;
            }
        }
        if let Some(bar) = components.scrollbars.get(&node) {
            let step = along(bar.direction);
            if step != 0.0 {
                let now = self.scrollbars.get(&node).copied().unwrap_or(bar.value);
                self.set_scrollbar(components, node, now + step * 0.1);
                return true;
            }
        }
        false
    }
}
