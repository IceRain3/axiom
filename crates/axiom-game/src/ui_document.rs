//! UI Toolkit documents (the UI Document component): a UXML subset styled
//! with a USS subset, laid out with a small flexbox and turned into
//! rectangles, text and images in screen pixels. Hosts draw the result
//! over the game view and report clicks back (`Game::click_ui_document`).
//!
//! Elements: `VisualElement` (and `ScrollView`, `GroupBox` as plain
//! boxes), `Label`, `Button`, `Image`, `Toggle`, `ProgressBar`,
//! `TextField` (shown, not editable). Attributes: `name`, `class`,
//! `style`, `text`, `label`, `value`, `low-value`, `high-value`, `title`,
//! `src` (Image). `<Style src="…uss"/>` loads a style sheet next to the
//! document.
//!
//! USS: selectors by type, `.class`, `#name`, `:hover`, `:checked`, and
//! descendant chains; properties `width`, `height`, `min-width`,
//! `min-height`, `flex-direction`, `flex-grow`, `justify-content`,
//! `align-items`, `align-self`, `margin*`, `padding*`, `position`,
//! `left`, `top`, `right`, `bottom`, `background-color`,
//! `background-image`, `-unity-background-image-tint-color`, `color`,
//! `font-size`, `-unity-text-align`, `white-space`, `border-width`,
//! `border-color`, `border-radius`, `opacity`, `display`, `visibility`.
use crate::media::DocumentState;
use axiom_core::{Error, Result};

pub const MAX_ELEMENTS: usize = 2048;
pub const MAX_SOURCE_BYTES: usize = 1 << 20;
const MAX_DEPTH: usize = 64;
const MAX_RULES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementKind {
    Element,
    Label,
    Button,
    Image,
    Toggle,
    ProgressBar,
    TextField,
}

impl ElementKind {
    fn parse(tag: &str) -> Option<Self> {
        Some(match tag {
            "VisualElement" | "ScrollView" | "GroupBox" | "Box" | "Foldout" => Self::Element,
            "Label" => Self::Label,
            "Button" => Self::Button,
            "Image" => Self::Image,
            "Toggle" => Self::Toggle,
            "ProgressBar" => Self::ProgressBar,
            "TextField" => Self::TextField,
            _ => return None,
        })
    }

    fn type_name(self) -> &'static str {
        match self {
            Self::Element => "VisualElement",
            Self::Label => "Label",
            Self::Button => "Button",
            Self::Image => "Image",
            Self::Toggle => "Toggle",
            Self::ProgressBar => "ProgressBar",
            Self::TextField => "TextField",
        }
    }

    /// Clicks reach scripts.
    pub fn clickable(self) -> bool {
        matches!(self, Self::Button | Self::Toggle)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub kind: ElementKind,
    /// The UXML type name (for type selectors of aliases like ScrollView).
    tag: String,
    pub name: String,
    pub classes: Vec<String>,
    pub text: String,
    pub value: f32,
    pub low: f32,
    pub high: f32,
    pub image: String,
    inline: Vec<(String, String)>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
struct Compound {
    tag: Option<String>,
    classes: Vec<String>,
    name: Option<String>,
    hover: bool,
    checked: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Rule {
    /// Outermost first; the last compound matches the element.
    chain: Vec<Compound>,
    specificity: (usize, usize, usize),
    order: usize,
    declarations: Vec<(String, String)>,
}

/// A parsed document with its style sheets.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UiTree {
    pub elements: Vec<Element>,
    rules: Vec<Rule>,
}

// ------------------------------------------------------------------ XML

struct Tag {
    name: String,
    attributes: Vec<(String, String)>,
}

enum Token {
    Open(Tag, bool),
    Close(String),
    Text(String),
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#10;", "\n")
        .replace("&amp;", "&")
}

fn tokens(source: &str) -> Result<Vec<Token>> {
    let bad = |what: &str| Error(format!("UXML: {what}"));
    let mut out = Vec::new();
    let mut rest = source;
    while !rest.is_empty() {
        let Some(start) = rest.find('<') else {
            out.push(Token::Text(unescape(rest)));
            break;
        };
        if start > 0 {
            out.push(Token::Text(unescape(&rest[..start])));
        }
        rest = &rest[start..];
        if let Some(body) = rest.strip_prefix("<!--") {
            let end = body.find("-->").ok_or_else(|| bad("unclosed comment"))?;
            rest = &body[end + 3..];
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") {
            let end = rest.find('>').ok_or_else(|| bad("unclosed declaration"))?;
            rest = &rest[end + 1..];
            continue;
        }
        // Find the end of the tag, outside quoted values.
        let mut quote = None;
        let mut end = None;
        for (index, character) in rest.char_indices().skip(1) {
            match (quote, character) {
                (None, '"' | '\'') => quote = Some(character),
                (Some(open), _) if open == character => quote = None,
                (None, '>') => {
                    end = Some(index);
                    break;
                }
                _ => {}
            }
        }
        let end = end.ok_or_else(|| bad("unclosed tag"))?;
        let inner = &rest[1..end];
        rest = &rest[end + 1..];
        if let Some(name) = inner.strip_prefix('/') {
            out.push(Token::Close(local(name.trim()).to_owned()));
            continue;
        }
        let (inner, closed) = match inner.strip_suffix('/') {
            Some(inner) => (inner, true),
            None => (inner, false),
        };
        let inner = inner.trim();
        let split = inner.find(char::is_whitespace).unwrap_or(inner.len());
        let name = local(&inner[..split]).to_owned();
        if name.is_empty() {
            return Err(bad("empty tag"));
        }
        let mut attributes = Vec::new();
        let mut text = inner[split..].trim_start();
        while !text.is_empty() {
            let equals = text
                .find('=')
                .ok_or_else(|| bad("attribute without value"))?;
            let key = text[..equals].trim().to_owned();
            let value = text[equals + 1..].trim_start();
            let quote = value
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'')
                .ok_or_else(|| bad("unquoted attribute"))?;
            let close = value[1..]
                .find(quote)
                .ok_or_else(|| bad("unclosed attribute"))?;
            attributes.push((key, unescape(&value[1..1 + close])));
            text = value[close + 2..].trim_start();
        }
        out.push(Token::Open(Tag { name, attributes }, closed));
    }
    Ok(out)
}

/// A tag name without its namespace prefix (`ui:Button` → `Button`).
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

// ------------------------------------------------------------------ USS

fn parse_compound(text: &str) -> Option<Compound> {
    let mut compound = Compound {
        tag: None,
        classes: Vec::new(),
        name: None,
        hover: false,
        checked: false,
    };
    let mut rest = text;
    let word_end = |s: &str| {
        s.find(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(s.len())
    };
    if !rest.starts_with(['.', '#', ':']) {
        let end = word_end(rest);
        if end == 0 {
            return None;
        }
        if &rest[..end] != "*" {
            compound.tag = Some(rest[..end].to_owned());
        }
        rest = &rest[end..];
    }
    while let Some(kind) = rest.chars().next() {
        let body = &rest[1..];
        let end = word_end(body);
        if end == 0 {
            return None;
        }
        let word = &body[..end];
        match kind {
            '.' => compound.classes.push(word.to_owned()),
            '#' => compound.name = Some(word.to_owned()),
            ':' => match word {
                "hover" => compound.hover = true,
                "checked" => compound.checked = true,
                // Other states never match here.
                _ => return None,
            },
            _ => return None,
        }
        rest = &body[end..];
    }
    Some(compound)
}

fn declarations(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|item| {
            let (key, value) = item.split_once(':')?;
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().to_owned();
            (!key.is_empty() && !value.is_empty()).then_some((key, value))
        })
        .collect()
}

fn parse_sheet(source: &str, rules: &mut Vec<Rule>) {
    // Drop comments.
    let mut text = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    text.push_str(rest);
    for block in text.split('}') {
        let Some((selectors, body)) = block.split_once('{') else {
            continue;
        };
        let declarations = declarations(body);
        for selector in selectors.split(',') {
            let chain: Option<Vec<Compound>> =
                selector.split_whitespace().map(parse_compound).collect();
            let Some(chain) = chain.filter(|chain| !chain.is_empty()) else {
                continue;
            };
            if rules.len() >= MAX_RULES {
                return;
            }
            let specificity = chain.iter().fold((0, 0, 0), |(a, b, c), compound| {
                (
                    a + usize::from(compound.name.is_some()),
                    b + compound.classes.len()
                        + usize::from(compound.hover)
                        + usize::from(compound.checked),
                    c + usize::from(compound.tag.is_some()),
                )
            });
            rules.push(Rule {
                chain,
                specificity,
                order: rules.len(),
                declarations: declarations.clone(),
            });
        }
    }
}

// ------------------------------------------------------------------ tree

impl UiTree {
    /// Parse a UXML document; `load` reads a style sheet by the `src` of a
    /// `<Style>` element (relative to the document).
    pub fn parse(source: &str, load: impl Fn(&str) -> Option<String>) -> Result<Self> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Error("UXML: the document is too large".into()));
        }
        let mut tree = UiTree::default();
        // The root fills the panel.
        tree.elements.push(Element {
            kind: ElementKind::Element,
            tag: "VisualElement".into(),
            name: String::new(),
            classes: vec!["unity-ui-document__root".into()],
            text: String::new(),
            value: 0.0,
            low: 0.0,
            high: 100.0,
            image: String::new(),
            inline: vec![("flex-grow".into(), "1".into())],
            parent: None,
            children: Vec::new(),
        });
        let mut stack: Vec<Option<usize>> = Vec::new();
        let mut seen_root = false;
        for token in tokens(source)? {
            match token {
                Token::Open(tag, closed) => {
                    if !seen_root {
                        if tag.name != "UXML" {
                            return Err(Error("UXML: the document must start with <UXML>".into()));
                        }
                        seen_root = true;
                        if !closed {
                            stack.push(Some(0));
                        }
                        continue;
                    }
                    if stack.is_empty() {
                        return Err(Error("UXML: content after </UXML>".into()));
                    }
                    if stack.len() > MAX_DEPTH {
                        return Err(Error("UXML: elements nest too deeply".into()));
                    }
                    let attribute = |key: &str| {
                        tag.attributes
                            .iter()
                            .find(|(name, _)| name == key)
                            .map(|(_, value)| value.as_str())
                    };
                    if tag.name == "Style" {
                        if let Some(sheet) = attribute("src").and_then(&load) {
                            parse_sheet(&sheet, &mut tree.rules);
                        }
                        if !closed {
                            stack.push(None);
                        }
                        continue;
                    }
                    let parent = stack.iter().rev().flatten().next().copied().unwrap_or(0);
                    let Some(kind) = ElementKind::parse(&tag.name) else {
                        // Unknown elements (templates, bindings) and their
                        // content are left out.
                        if !closed {
                            stack.push(None);
                        }
                        continue;
                    };
                    if stack.last().is_some_and(Option::is_none) {
                        if !closed {
                            stack.push(None);
                        }
                        continue;
                    }
                    if tree.elements.len() >= MAX_ELEMENTS {
                        return Err(Error("UXML: too many elements".into()));
                    }
                    let number = |key: &str, default: f32| {
                        attribute(key)
                            .and_then(|value| value.trim().parse::<f32>().ok())
                            .filter(|value| value.is_finite())
                            .unwrap_or(default)
                    };
                    let text = attribute("text")
                        .or_else(|| attribute("label"))
                        .or_else(|| attribute("title"))
                        .or(if kind == ElementKind::TextField {
                            attribute("value")
                        } else {
                            None
                        })
                        .unwrap_or_default();
                    let value = match attribute("value") {
                        Some("true") => 1.0,
                        Some("false") => 0.0,
                        _ => number("value", 0.0),
                    };
                    let index = tree.elements.len();
                    tree.elements.push(Element {
                        kind,
                        tag: tag.name.clone(),
                        name: attribute("name")
                            .unwrap_or_default()
                            .chars()
                            .take(128)
                            .collect(),
                        classes: attribute("class")
                            .unwrap_or_default()
                            .split_whitespace()
                            .take(32)
                            .map(str::to_owned)
                            .collect(),
                        text: text.chars().take(4096).collect(),
                        value,
                        low: number("low-value", 0.0),
                        high: number("high-value", 100.0),
                        image: attribute("src").unwrap_or_default().to_owned(),
                        inline: declarations(attribute("style").unwrap_or_default()),
                        parent: Some(parent),
                        children: Vec::new(),
                    });
                    tree.elements[parent].children.push(index);
                    if !closed {
                        stack.push(Some(index));
                    }
                }
                Token::Close(name) => {
                    if stack.pop().is_none() {
                        return Err(Error(format!("UXML: unexpected </{name}>")));
                    }
                }
                Token::Text(text) => {
                    // Text inside a Label or Button is its text.
                    let text = text.trim();
                    if let (false, Some(Some(index))) = (text.is_empty(), stack.last()) {
                        let element = &mut tree.elements[*index];
                        if element.text.is_empty() && element.kind != ElementKind::Element {
                            element.text = text.chars().take(4096).collect();
                        }
                    }
                }
            }
        }
        if !seen_root {
            return Err(Error("UXML: the document must start with <UXML>".into()));
        }
        if !stack.is_empty() {
            return Err(Error("UXML: unclosed elements".into()));
        }
        tree.rules
            .sort_by_key(|rule| (rule.specificity, rule.order));
        Ok(tree)
    }

    /// The element named `name`.
    pub fn find(&self, name: &str) -> Option<usize> {
        self.elements
            .iter()
            .position(|element| element.name == name)
    }

    fn matches(&self, compound: &Compound, index: usize, state: &States) -> bool {
        let element = &self.elements[index];
        compound
            .tag
            .as_ref()
            .is_none_or(|tag| *tag == element.tag || tag == element.kind.type_name())
            && compound
                .name
                .as_ref()
                .is_none_or(|name| *name == element.name)
            && compound
                .classes
                .iter()
                .all(|class| element.classes.contains(class))
            && (!compound.hover || state.hovered.contains(&index))
            && (!compound.checked || state.checked(self, index))
    }

    fn rule_matches(&self, rule: &Rule, index: usize, state: &States) -> bool {
        let Some((last, ancestors)) = rule.chain.split_last() else {
            return false;
        };
        if !self.matches(last, index, state) {
            return false;
        }
        let mut current = self.elements[index].parent;
        for compound in ancestors.iter().rev() {
            loop {
                let Some(ancestor) = current else {
                    return false;
                };
                current = self.elements[ancestor].parent;
                if self.matches(compound, ancestor, state) {
                    break;
                }
            }
        }
        true
    }
}

// ------------------------------------------------------------------ style

#[derive(Debug, Clone, Copy, PartialEq)]
enum Length {
    Auto,
    Px(f32),
    Percent(f32),
}

impl Length {
    fn resolve(self, base: f32) -> Option<f32> {
        match self {
            Length::Auto => None,
            Length::Px(value) => Some(value),
            Length::Percent(value) => Some(base * value / 100.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Align {
    Start,
    Center,
    End,
    Stretch,
    SpaceBetween,
    SpaceAround,
}

#[derive(Debug, Clone, PartialEq)]
struct Style {
    width: Length,
    height: Length,
    min: [Length; 2],
    row: bool,
    grow: f32,
    justify: Align,
    align_items: Align,
    align_self: Option<Align>,
    margin: [Length; 4],
    padding: [Length; 4],
    absolute: bool,
    offsets: [Length; 4],
    background: [f32; 4],
    background_image: String,
    image_tint: [f32; 4],
    border_width: f32,
    border_color: [f32; 4],
    radius: f32,
    opacity: f32,
    display: bool,
    visible: bool,
    // Inherited.
    color: [f32; 4],
    font_size: f32,
    /// (horizontal, vertical): 0 start, 1 centre, 2 end.
    text_align: (u8, u8),
    wrap: bool,
}

impl Style {
    fn root() -> Self {
        Self {
            width: Length::Auto,
            height: Length::Auto,
            min: [Length::Auto; 2],
            row: false,
            grow: 0.0,
            justify: Align::Start,
            align_items: Align::Stretch,
            align_self: None,
            margin: [Length::Px(0.0); 4],
            padding: [Length::Px(0.0); 4],
            absolute: false,
            offsets: [Length::Auto; 4],
            background: [0.0; 4],
            background_image: String::new(),
            image_tint: [1.0; 4],
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 1.0],
            radius: 0.0,
            opacity: 1.0,
            display: true,
            visible: true,
            color: [0.0, 0.0, 0.0, 1.0],
            font_size: 14.0,
            text_align: (0, 0),
            wrap: false,
        }
    }

    /// The defaults of an element under `parent` (inherited values kept).
    fn child_of(parent: &Style, kind: ElementKind) -> Self {
        let mut style = Self {
            color: parent.color,
            font_size: parent.font_size,
            text_align: parent.text_align,
            wrap: parent.wrap,
            visible: parent.visible,
            ..Self::root()
        };
        // Unity's default theme, roughly.
        let px = Length::Px;
        match kind {
            ElementKind::Button => {
                style.background = srgb(0.345, 0.345, 0.345, 1.0);
                style.color = srgb(0.93, 0.93, 0.93, 1.0);
                style.border_width = 1.0;
                style.border_color = srgb(0.14, 0.14, 0.14, 1.0);
                style.radius = 3.0;
                style.padding = [px(2.0), px(6.0), px(2.0), px(6.0)];
                style.margin = [px(1.0), px(3.0), px(1.0), px(3.0)];
                style.text_align = (1, 1);
            }
            ElementKind::Label | ElementKind::Toggle | ElementKind::TextField => {
                style.padding = [px(1.0), px(2.0), px(1.0), px(2.0)];
                style.margin = [px(1.0), px(3.0), px(1.0), px(3.0)];
            }
            ElementKind::ProgressBar => {
                style.height = px(20.0);
                style.margin = [px(1.0), px(3.0), px(1.0), px(3.0)];
                style.text_align = (1, 1);
            }
            _ => {}
        }
        style
    }

    fn apply(&mut self, key: &str, value: &str) {
        let value = value.trim().trim_end_matches("!important").trim();
        match key {
            "width" => self.width = length(value).unwrap_or(self.width),
            "height" => self.height = length(value).unwrap_or(self.height),
            "min-width" => self.min[0] = length(value).unwrap_or(self.min[0]),
            "min-height" => self.min[1] = length(value).unwrap_or(self.min[1]),
            "flex-direction" => self.row = value.starts_with("row"),
            "flex-grow" => self.grow = number(value).unwrap_or(self.grow).clamp(0.0, 1000.0),
            "flex" => {
                if let Some(grow) = value.split_whitespace().next().and_then(number) {
                    self.grow = grow.clamp(0.0, 1000.0);
                }
            }
            "justify-content" => self.justify = align(value).unwrap_or(self.justify),
            "align-items" => self.align_items = align(value).unwrap_or(self.align_items),
            "align-self" => self.align_self = align(value),
            "margin" => {
                if let Some(sides) = sides(value) {
                    self.margin = sides;
                }
            }
            "padding" => {
                if let Some(sides) = sides(value) {
                    self.padding = sides;
                }
            }
            "position" => self.absolute = value == "absolute",
            "display" => self.display = value != "none",
            "visibility" => self.visible = value != "hidden",
            "opacity" => self.opacity = number(value).unwrap_or(self.opacity).clamp(0.0, 1.0),
            "background-color" => self.background = color(value).unwrap_or(self.background),
            "background-image" => self.background_image = url(value).unwrap_or_default(),
            "-unity-background-image-tint-color" => {
                self.image_tint = color(value).unwrap_or(self.image_tint)
            }
            "color" => self.color = color(value).unwrap_or(self.color),
            "font-size" => {
                self.font_size = length(value)
                    .and_then(|length| length.resolve(self.font_size))
                    .unwrap_or(self.font_size)
                    .clamp(1.0, 512.0)
            }
            "-unity-text-align" => {
                let (vertical, horizontal) = value.split_once('-').unwrap_or(("upper", "left"));
                let v = match vertical {
                    "middle" => 1,
                    "lower" => 2,
                    _ => 0,
                };
                let h = match horizontal {
                    "center" => 1,
                    "right" => 2,
                    _ => 0,
                };
                self.text_align = (h, v);
            }
            "white-space" => self.wrap = value == "normal",
            "border-width" => {
                self.border_width = number(value.trim_end_matches("px"))
                    .unwrap_or(self.border_width)
                    .clamp(0.0, 100.0)
            }
            "border-color" => self.border_color = color(value).unwrap_or(self.border_color),
            "border-radius" => {
                self.radius = number(value.trim_end_matches("px"))
                    .unwrap_or(self.radius)
                    .clamp(0.0, 1000.0)
            }
            _ => {
                for (index, side) in ["top", "right", "bottom", "left"].iter().enumerate() {
                    if key == *side {
                        self.offsets[index] = length(value).unwrap_or(Length::Auto);
                    } else if key.strip_prefix("margin-") == Some(side) {
                        self.margin[index] = length(value).unwrap_or(self.margin[index]);
                    } else if key.strip_prefix("padding-") == Some(side) {
                        self.padding[index] = length(value).unwrap_or(self.padding[index]);
                    }
                }
            }
        }
    }
}

fn number(value: &str) -> Option<f32> {
    value
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|value| value.is_finite() && value.abs() <= 1e6)
}

fn length(value: &str) -> Option<Length> {
    let value = value.trim();
    if value == "auto" {
        return Some(Length::Auto);
    }
    if let Some(percent) = value.strip_suffix('%') {
        return number(percent).map(Length::Percent);
    }
    number(value.trim_end_matches("px")).map(Length::Px)
}

fn sides(value: &str) -> Option<[Length; 4]> {
    let parts: Option<Vec<Length>> = value.split_whitespace().map(length).collect();
    Some(match parts?.as_slice() {
        [all] => [*all; 4],
        [vertical, horizontal] => [*vertical, *horizontal, *vertical, *horizontal],
        [top, horizontal, bottom] => [*top, *horizontal, *bottom, *horizontal],
        [top, right, bottom, left] => [*top, *right, *bottom, *left],
        _ => return None,
    })
}

fn align(value: &str) -> Option<Align> {
    Some(match value {
        "flex-start" | "start" => Align::Start,
        "center" => Align::Center,
        "flex-end" | "end" => Align::End,
        "stretch" | "auto" => Align::Stretch,
        "space-between" => Align::SpaceBetween,
        "space-around" | "space-evenly" => Align::SpaceAround,
        _ => return None,
    })
}

/// A path next to `document` (or under the root when absolute-style).
pub fn beside(document: &str, path: &str) -> String {
    let path = path.trim_start_matches('/');
    if path.starts_with("Assets/") || !document.contains('/') {
        return path.to_owned();
    }
    let folder = &document[..document.rfind('/').unwrap_or(0)];
    let mut parts: Vec<&str> = folder.split('/').collect();
    for part in path.split('/') {
        match part {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            part => parts.push(part),
        }
    }
    parts.join("/")
}

fn url(value: &str) -> Option<String> {
    let inner = value
        .strip_prefix("url(")
        .or_else(|| value.strip_prefix("resource("))?
        .strip_suffix(')')?
        .trim()
        .trim_matches(['"', '\'']);
    let inner = inner.strip_prefix("project://database/").unwrap_or(inner);
    let inner = inner.split('?').next().unwrap_or(inner);
    (!inner.is_empty() && inner.len() <= 1024).then(|| inner.to_owned())
}

/// Display (sRGB) colour from 0–1 components.
fn srgb(r: f32, g: f32, b: f32, a: f32) -> [f32; 4] {
    [r, g, b, a]
}

/// A USS colour: `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()` or a
/// common name.
pub fn color(value: &str) -> Option<[f32; 4]> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        let digits: Option<Vec<u8>> = hex
            .chars()
            .map(|c| c.to_digit(16).map(|d| d as u8))
            .collect();
        let digits = digits?;
        let channel = |high: u8, low: u8| f32::from(high * 16 + low) / 255.0;
        return match digits.as_slice() {
            [r, g, b] => Some([channel(*r, *r), channel(*g, *g), channel(*b, *b), 1.0]),
            [r1, r2, g1, g2, b1, b2] => {
                Some([channel(*r1, *r2), channel(*g1, *g2), channel(*b1, *b2), 1.0])
            }
            [r1, r2, g1, g2, b1, b2, a1, a2] => Some([
                channel(*r1, *r2),
                channel(*g1, *g2),
                channel(*b1, *b2),
                channel(*a1, *a2),
            ]),
            _ => None,
        };
    }
    if let Some(inner) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
        .and_then(|inner| inner.strip_suffix(')'))
    {
        let parts: Option<Vec<f32>> = inner.split(',').map(number).collect();
        let parts = parts?;
        let rgb = |v: f32| (v / 255.0).clamp(0.0, 1.0);
        return match parts.as_slice() {
            [r, g, b] => Some([rgb(*r), rgb(*g), rgb(*b), 1.0]),
            [r, g, b, a] => Some([rgb(*r), rgb(*g), rgb(*b), a.clamp(0.0, 1.0)]),
            _ => None,
        };
    }
    Some(match value {
        "white" => [1.0; 4],
        "black" => [0.0, 0.0, 0.0, 1.0],
        "red" => [1.0, 0.0, 0.0, 1.0],
        "green" => [0.0, 0.5, 0.0, 1.0],
        "lime" => [0.0, 1.0, 0.0, 1.0],
        "blue" => [0.0, 0.0, 1.0, 1.0],
        "yellow" => [1.0, 1.0, 0.0, 1.0],
        "orange" => [1.0, 0.65, 0.0, 1.0],
        "gray" | "grey" => [0.5, 0.5, 0.5, 1.0],
        "clear" | "transparent" | "initial" => [0.0; 4],
        _ => return None,
    })
}

// ------------------------------------------------------------------ layout

/// Element states for `:hover` / `:checked` and script changes.
struct States<'a> {
    hovered: Vec<usize>,
    document: Option<&'a DocumentState>,
}

impl States<'_> {
    fn checked(&self, tree: &UiTree, index: usize) -> bool {
        let element = &tree.elements[index];
        self.document
            .and_then(|document| document.values.get(&element.name))
            .copied()
            .unwrap_or(element.value)
            > 0.5
    }
}

/// Something to draw, in screen pixels (origin top left).
#[derive(Debug, Clone, PartialEq)]
pub enum UiDraw {
    Rect {
        rect: [f32; 4],
        color: [f32; 4],
    },
    /// A frame `width` pixels wide inside `rect`.
    Border {
        rect: [f32; 4],
        width: f32,
        color: [f32; 4],
    },
    Image {
        rect: [f32; 4],
        path: String,
        tint: [f32; 4],
    },
    /// One line of text with its top-left corner at `origin`.
    Text {
        origin: [f32; 2],
        size: f32,
        color: [f32; 4],
        text: String,
        clip: [f32; 4],
    },
}

/// A laid-out document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiFrame {
    pub draws: Vec<UiDraw>,
    /// Clickable elements (Buttons, Toggles), last drawn last:
    /// (rect, element index, name).
    pub hits: Vec<([f32; 4], usize, String)>,
    /// The rectangle of every element (x, y, width, height).
    pub rects: Vec<[f32; 4]>,
}

impl UiFrame {
    /// The clickable element under a point, topmost first.
    pub fn hit(&self, point: [f32; 2]) -> Option<(usize, &str)> {
        self.hits
            .iter()
            .rev()
            .find(|(rect, _, _)| inside(*rect, point))
            .map(|(_, index, name)| (*index, name.as_str()))
    }
}

fn inside(rect: [f32; 4], point: [f32; 2]) -> bool {
    point[0] >= rect[0]
        && point[1] >= rect[1]
        && point[0] < rect[0] + rect[2]
        && point[1] < rect[1] + rect[3]
}

/// Text measuring: (text, font size) → (width, height) of one line.
pub type Measure<'a> = &'a dyn Fn(&str, f32) -> [f32; 2];

/// An approximate measure for hosts without fonts (tests, headless).
pub fn rough_measure(text: &str, size: f32) -> [f32; 2] {
    [text.chars().count() as f32 * size * 0.55, size * 1.2]
}

struct Layout<'a> {
    tree: &'a UiTree,
    styles: Vec<Style>,
    texts: Vec<String>,
    measure: Measure<'a>,
    rects: Vec<[f32; 4]>,
}

impl UiTree {
    /// Lay the document out in a `size` (pixels) panel scaled by `scale`
    /// and list what to draw. `hovered` is the pointer (pixels).
    pub fn layout(
        &self,
        size: [f32; 2],
        scale: f32,
        document: Option<&DocumentState>,
        pointer: Option<[f32; 2]>,
        measure: Measure<'_>,
    ) -> UiFrame {
        let scale = scale.clamp(0.05, 20.0);
        let panel = [size[0] / scale, size[1] / scale];
        // Hover needs the layout: lay out once without, then again with
        // the hovered chain when the pointer is over something.
        let mut states = States {
            hovered: Vec::new(),
            document,
        };
        let mut layout = self.lay(panel, &states, measure);
        if let Some(point) = pointer.map(|p| [p[0] / scale, p[1] / scale]) {
            let hovered: Vec<usize> = (0..self.elements.len())
                .filter(|&index| layout.styles[index].display && inside(layout.rects[index], point))
                .collect();
            if !hovered.is_empty() {
                states.hovered = hovered;
                layout = self.lay(panel, &states, measure);
            }
        }
        let mut frame = UiFrame {
            rects: layout
                .rects
                .iter()
                .map(|r| [r[0] * scale, r[1] * scale, r[2] * scale, r[3] * scale])
                .collect(),
            ..UiFrame::default()
        };
        layout.draw(
            0,
            scale,
            1.0,
            [0.0, 0.0, size[0], size[1]],
            &states,
            &mut frame,
        );
        frame
    }

    fn lay<'a>(&'a self, panel: [f32; 2], states: &States, measure: Measure<'a>) -> Layout<'a> {
        let count = self.elements.len();
        let mut styles: Vec<Style> = Vec::with_capacity(count);
        let mut texts = Vec::with_capacity(count);
        for (index, element) in self.elements.iter().enumerate() {
            let mut style = match element.parent {
                Some(parent) => Style::child_of(&styles[parent], element.kind),
                None => Style::root(),
            };
            for rule in &self.rules {
                if self.rule_matches(rule, index, states) {
                    for (key, value) in &rule.declarations {
                        style.apply(key, value);
                    }
                }
            }
            for (key, value) in &element.inline {
                style.apply(key, value);
            }
            let mut text = element.text.clone();
            if let Some(document) = states.document {
                if let Some(shown) = document.shown.get(&element.name) {
                    style.display = *shown;
                }
                if let Some(changed) = document.texts.get(&element.name) {
                    text = changed.clone();
                }
            }
            if element.kind == ElementKind::Image && style.background_image.is_empty() {
                style.background_image = element.image.clone();
            }
            styles.push(style);
            texts.push(text);
        }
        let mut layout = Layout {
            tree: self,
            styles,
            texts,
            measure,
            rects: vec![[0.0; 4]; count],
        };
        layout.rects[0] = [0.0, 0.0, panel[0], panel[1]];
        layout.place_children(0);
        layout
    }
}

impl Layout<'_> {
    fn pad(&self, index: usize, base: f32) -> [f32; 4] {
        self.styles[index]
            .padding
            .map(|side| side.resolve(base).unwrap_or(0.0))
    }

    fn margin(&self, index: usize, base: f32) -> [f32; 4] {
        self.styles[index]
            .margin
            .map(|side| side.resolve(base).unwrap_or(0.0))
    }

    /// Lines of an element's text within `width` (wrapping when allowed).
    fn lines(&self, index: usize, width: Option<f32>) -> Vec<String> {
        let style = &self.styles[index];
        let mut lines = Vec::new();
        for paragraph in self.texts[index].split('\n') {
            let Some(width) = width.filter(|_| style.wrap) else {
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
                if !line.is_empty() && (self.measure)(&candidate, style.font_size)[0] > width {
                    lines.push(std::mem::replace(&mut line, word.to_owned()));
                } else {
                    line = candidate;
                }
            }
            lines.push(line);
        }
        lines
    }

    fn line_height(&self, index: usize) -> f32 {
        (self.measure)("Ag", self.styles[index].font_size)[1]
    }

    /// Content size (inside padding) of an element, given its width.
    fn content(&self, index: usize, width: Option<f32>, base: [f32; 2]) -> [f32; 2] {
        let element = &self.tree.elements[index];
        let style = &self.styles[index];
        let mut size = [0.0f32, 0.0f32];
        let has_text = matches!(
            element.kind,
            ElementKind::Label | ElementKind::Button | ElementKind::TextField | ElementKind::Toggle
        );
        if has_text && !self.texts[index].is_empty() {
            let lines = self.lines(index, width);
            for line in &lines {
                size[0] = size[0].max((self.measure)(line, style.font_size)[0]);
            }
            size[1] = lines.len() as f32 * self.line_height(index);
        }
        if element.kind == ElementKind::Toggle {
            let check = style.font_size * 1.1;
            size[0] += check + 4.0;
            size[1] = size[1].max(check);
        }
        if element.kind == ElementKind::TextField {
            size[1] = size[1].max(self.line_height(index));
            size[0] = size[0].max(60.0);
        }
        // Children in flow.
        let (mut main, mut cross) = (0.0f32, 0.0f32);
        for &child in &element.children {
            if self.styles[child].absolute || !self.styles[child].display {
                continue;
            }
            let outer = self.outer(child, base);
            let (child_main, child_cross) = if style.row {
                (outer[0], outer[1])
            } else {
                (outer[1], outer[0])
            };
            main += child_main;
            cross = cross.max(child_cross);
        }
        let children = if style.row {
            [main, cross]
        } else {
            [cross, main]
        };
        [size[0].max(children[0]), size[1].max(children[1])]
    }

    /// Preferred border-box size of an element plus its margins.
    fn outer(&self, index: usize, base: [f32; 2]) -> [f32; 2] {
        let size = self.preferred(index, base);
        let margin = self.margin(index, base[0]);
        [
            size[0] + margin[1] + margin[3],
            size[1] + margin[0] + margin[2],
        ]
    }

    fn preferred(&self, index: usize, base: [f32; 2]) -> [f32; 2] {
        let style = &self.styles[index];
        let pad = self.pad(index, base[0]);
        let border = style.border_width * 2.0;
        let width = style.width.resolve(base[0]);
        let height = style.height.resolve(base[1]);
        let inner_width = width.map(|w| (w - pad[1] - pad[3] - border).max(0.0));
        let content = if width.is_some() && height.is_some() {
            [0.0, 0.0]
        } else {
            self.content(index, inner_width, base)
        };
        let mut size = [
            width.unwrap_or(content[0] + pad[1] + pad[3] + border),
            height.unwrap_or(content[1] + pad[0] + pad[2] + border),
        ];
        for axis in 0..2 {
            if let Some(min) = style.min[axis].resolve(base[axis]) {
                size[axis] = size[axis].max(min);
            }
        }
        size
    }

    /// Place the children of `index`, whose rect is already set.
    fn place_children(&mut self, index: usize) {
        let rect = self.rects[index];
        let style = self.styles[index].clone();
        let pad = self.pad(index, rect[2]);
        let border = style.border_width;
        let inner = [
            rect[0] + pad[3] + border,
            rect[1] + pad[0] + border,
            (rect[2] - pad[1] - pad[3] - border * 2.0).max(0.0),
            (rect[3] - pad[0] - pad[2] - border * 2.0).max(0.0),
        ];
        let base = [inner[2], inner[3]];
        let children = self.tree.elements[index].children.clone();
        let flow: Vec<usize> = children
            .iter()
            .copied()
            .filter(|&child| self.styles[child].display && !self.styles[child].absolute)
            .collect();
        let (main_axis, cross_axis) = if style.row { (0, 1) } else { (1, 0) };
        let mut sizes: Vec<[f32; 2]> = flow
            .iter()
            .map(|&child| self.preferred(child, base))
            .collect();
        let margins: Vec<[f32; 4]> = flow
            .iter()
            .map(|&child| self.margin(child, base[0]))
            .collect();
        let main_margin = |margin: &[f32; 4]| {
            if style.row {
                margin[1] + margin[3]
            } else {
                margin[0] + margin[2]
            }
        };
        let used: f32 = sizes
            .iter()
            .zip(&margins)
            .map(|(size, margin)| size[main_axis] + main_margin(margin))
            .sum();
        let free = base[main_axis] - used;
        let grow: f32 = flow.iter().map(|&child| self.styles[child].grow).sum();
        if free > 0.0 && grow > 0.0 {
            for (size, &child) in sizes.iter_mut().zip(&flow) {
                size[main_axis] += free * self.styles[child].grow / grow;
            }
        }
        let left = if grow > 0.0 { 0.0 } else { free.max(0.0) };
        let count = flow.len() as f32;
        let (mut cursor, gap) = match style.justify {
            Align::Center => (left / 2.0, 0.0),
            Align::End => (left, 0.0),
            Align::SpaceBetween if count > 1.0 => (0.0, left / (count - 1.0)),
            Align::SpaceAround if count > 0.0 => (left / count / 2.0, left / count),
            _ => (0.0, 0.0),
        };
        for ((child, mut size), margin) in flow.iter().copied().zip(sizes).zip(&margins) {
            let (lead, trail, cross_lead, cross_trail) = if style.row {
                (margin[3], margin[1], margin[0], margin[2])
            } else {
                (margin[0], margin[2], margin[3], margin[1])
            };
            let align = self.styles[child].align_self.unwrap_or(style.align_items);
            let cross_space = base[cross_axis] - cross_lead - cross_trail;
            let fixed_cross = if style.row {
                self.styles[child].height
            } else {
                self.styles[child].width
            };
            if align == Align::Stretch && fixed_cross == Length::Auto {
                size[cross_axis] = cross_space.max(0.0);
            }
            let cross = match align {
                Align::Center => (cross_space - size[cross_axis]) / 2.0,
                Align::End => cross_space - size[cross_axis],
                _ => 0.0,
            } + cross_lead;
            let main = cursor + lead;
            let mut position = [0.0; 2];
            position[main_axis] = inner[main_axis] + main;
            position[cross_axis] = inner[cross_axis] + cross;
            self.rects[child] = [position[0], position[1], size[0], size[1]];
            cursor = main + size[main_axis] + trail + gap;
            self.place_children(child);
        }
        let absolute: Vec<usize> = children
            .into_iter()
            .filter(|&child| self.styles[child].display && self.styles[child].absolute)
            .collect();
        for child in absolute {
            // Absolute elements sit against the parent's padding box.
            let size = self.preferred(child, base);
            let offsets = self.styles[child].offsets;
            let [left, right] = [offsets[3], offsets[1]].map(|side| side.resolve(base[0]));
            let [top, bottom] = [offsets[0], offsets[2]].map(|side| side.resolve(base[1]));
            let mut rect = [inner[0], inner[1], size[0], size[1]];
            match (left, right) {
                (Some(left), Some(right)) if self.styles[child].width == Length::Auto => {
                    rect[0] = inner[0] + left;
                    rect[2] = (inner[2] - left - right).max(0.0);
                }
                (Some(left), _) => rect[0] = inner[0] + left,
                (None, Some(right)) => rect[0] = inner[0] + inner[2] - right - size[0],
                _ => {}
            }
            match (top, bottom) {
                (Some(top), Some(bottom)) if self.styles[child].height == Length::Auto => {
                    rect[1] = inner[1] + top;
                    rect[3] = (inner[3] - top - bottom).max(0.0);
                }
                (Some(top), _) => rect[1] = inner[1] + top,
                (None, Some(bottom)) => rect[1] = inner[1] + inner[3] - bottom - size[1],
                _ => {}
            }
            self.rects[child] = rect;
            self.place_children(child);
        }
    }

    fn draw(
        &self,
        index: usize,
        scale: f32,
        opacity: f32,
        clip: [f32; 4],
        states: &States,
        frame: &mut UiFrame,
    ) {
        let style = &self.styles[index];
        if !style.display {
            return;
        }
        let element = &self.tree.elements[index];
        let opacity = opacity * style.opacity;
        let r = self.rects[index];
        let rect = [r[0] * scale, r[1] * scale, r[2] * scale, r[3] * scale];
        let fade = |color: [f32; 4]| [color[0], color[1], color[2], color[3] * opacity];
        if style.visible {
            if style.background[3] > 0.0 {
                frame.draws.push(UiDraw::Rect {
                    rect,
                    color: fade(style.background),
                });
            }
            if !style.background_image.is_empty() {
                frame.draws.push(UiDraw::Image {
                    rect,
                    path: style.background_image.clone(),
                    tint: fade(style.image_tint),
                });
            }
            let pad = self.pad(index, r[2]).map(|v| v * scale);
            let border = style.border_width * scale;
            let inner = [
                rect[0] + pad[3] + border,
                rect[1] + pad[0] + border,
                (rect[2] - pad[1] - pad[3] - border * 2.0).max(0.0),
                (rect[3] - pad[0] - pad[2] - border * 2.0).max(0.0),
            ];
            let mut text_box = inner;
            match element.kind {
                ElementKind::Toggle => {
                    let side = style.font_size * 1.1 * scale;
                    let box_rect = [inner[0], inner[1] + (inner[3] - side) / 2.0, side, side];
                    frame.draws.push(UiDraw::Rect {
                        rect: box_rect,
                        color: fade(srgb(0.95, 0.95, 0.95, 1.0)),
                    });
                    frame.draws.push(UiDraw::Border {
                        rect: box_rect,
                        width: scale.max(1.0),
                        color: fade(srgb(0.3, 0.3, 0.3, 1.0)),
                    });
                    if states.checked(self.tree, index) {
                        let inset = side * 0.25;
                        frame.draws.push(UiDraw::Rect {
                            rect: [
                                box_rect[0] + inset,
                                box_rect[1] + inset,
                                side - inset * 2.0,
                                side - inset * 2.0,
                            ],
                            color: fade(srgb(0.2, 0.45, 0.85, 1.0)),
                        });
                    }
                    text_box[0] += side + 4.0 * scale;
                    text_box[2] = (text_box[2] - side - 4.0 * scale).max(0.0);
                }
                ElementKind::ProgressBar => {
                    let value = states
                        .document
                        .and_then(|document| document.values.get(&element.name))
                        .copied()
                        .unwrap_or(element.value);
                    let span = element.high - element.low;
                    let fraction = if span.abs() > 1e-6 {
                        ((value - element.low) / span).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    frame.draws.push(UiDraw::Rect {
                        rect: inner,
                        color: fade(srgb(0.16, 0.16, 0.16, 1.0)),
                    });
                    frame.draws.push(UiDraw::Rect {
                        rect: [inner[0], inner[1], inner[2] * fraction, inner[3]],
                        color: fade(srgb(0.28, 0.6, 0.95, 1.0)),
                    });
                }
                ElementKind::TextField => {
                    frame.draws.push(UiDraw::Rect {
                        rect: inner,
                        color: fade(srgb(0.16, 0.16, 0.16, 1.0)),
                    });
                }
                _ => {}
            }
            if style.border_width > 0.0 && style.border_color[3] > 0.0 {
                frame.draws.push(UiDraw::Border {
                    rect,
                    width: border,
                    color: fade(style.border_color),
                });
            }
            let shows_text = !matches!(element.kind, ElementKind::Element | ElementKind::Image);
            if shows_text && !self.texts[index].is_empty() {
                let lines = self.lines(index, Some(text_box[2] / scale));
                let line_height = self.line_height(index) * scale;
                let size = style.font_size * scale;
                let total = line_height * lines.len() as f32;
                let top = match style.text_align.1 {
                    1 => text_box[1] + (text_box[3] - total) / 2.0,
                    2 => text_box[1] + text_box[3] - total,
                    _ => text_box[1],
                };
                let color = if element.kind == ElementKind::TextField {
                    srgb(0.9, 0.9, 0.9, 1.0)
                } else {
                    style.color
                };
                for (number, line) in lines.into_iter().enumerate() {
                    let width = (self.measure)(&line, style.font_size)[0] * scale;
                    let x = match style.text_align.0 {
                        1 => text_box[0] + (text_box[2] - width) / 2.0,
                        2 => text_box[0] + text_box[2] - width,
                        _ => text_box[0],
                    };
                    frame.draws.push(UiDraw::Text {
                        origin: [x, top + line_height * number as f32],
                        size,
                        color: fade(color),
                        text: line,
                        clip,
                    });
                }
            }
            if element.kind.clickable() {
                frame.hits.push((rect, index, element.name.clone()));
            }
        }
        for &child in &element.children {
            self.draw(child, scale, opacity, clip, states, frame);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<ui:UXML xmlns:ui="UnityEngine.UIElements">
    <Style src="menu.uss" />
    <!-- a comment -->
    <ui:VisualElement name="panel" class="panel">
        <ui:Label name="title" text="Axiom &amp; friends" />
        <ui:Button name="start" text="Start" class="big" />
        <ui:Button name="quit">Quit</ui:Button>
        <ui:Toggle name="music" label="Music" value="true" />
        <ui:ProgressBar name="health" value="25" high-value="50" title="HP" />
        <ui:Unknown><ui:Label text="skipped" /></ui:Unknown>
    </ui:VisualElement>
    <ui:Label name="corner" text="v1" style="position: absolute; right: 10px; bottom: 5px;" />
</ui:UXML>"#;

    const SHEET: &str = "/* styles */
.panel { width: 400px; padding: 10px; background-color: #202020; align-items: center; }
.panel Button { width: 200px; height: 40px; }
Button.big:hover { background-color: rgb(255, 0, 0); }
#title { font-size: 30px; color: white; }";

    fn tree() -> UiTree {
        UiTree::parse(MENU, |path| (path == "menu.uss").then(|| SHEET.to_owned())).unwrap()
    }

    #[test]
    fn documents_parse_with_their_styles() {
        let tree = tree();
        let names: Vec<&str> = tree.elements.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["", "panel", "title", "start", "quit", "music", "health", "corner"]
        );
        assert_eq!(tree.elements[2].text, "Axiom & friends");
        assert_eq!(tree.elements[4].text, "Quit");
        assert_eq!(tree.elements[5].value, 1.0);
        assert_eq!(tree.elements[6].high, 50.0);
        for broken in [
            "<VisualElement/>",
            "<ui:UXML><ui:Label>",
            "<ui:UXML></ui:UXML></ui:UXML>",
            "<ui:UXML><ui:Label text=unquoted /></ui:UXML>",
            "<ui:UXML><!-- open </ui:UXML>",
        ] {
            assert!(UiTree::parse(broken, |_| None).is_err(), "{broken}");
        }
        assert_eq!(color("#ff000080"), Some([1.0, 0.0, 0.0, 128.0 / 255.0]));
        assert_eq!(color("#0f0"), Some([0.0, 1.0, 0.0, 1.0]));
        assert_eq!(color("rgba(0, 0, 255, 0.5)"), Some([0.0, 0.0, 1.0, 0.5]));
        assert_eq!(color("nope"), None);
    }

    #[test]
    fn layout_follows_flexbox_and_reports_hits() {
        let tree = tree();
        let frame = tree.layout([800.0, 600.0], 1.0, None, None, &rough_measure);
        let panel = frame.rects[1];
        assert_eq!(panel[2], 400.0);
        // Centred children (align-items: center), stacked in a column.
        let start = frame.rects[3];
        assert_eq!((start[2], start[3]), (200.0, 40.0));
        assert!((start[0] - (10.0 + (380.0 - 200.0) / 2.0)).abs() < 1e-3);
        assert!(start[1] > frame.rects[2][1]);
        // The absolute label sits in the bottom-right corner.
        let corner = frame.rects[7];
        assert!((corner[0] + corner[2] - 790.0).abs() < 1e-3);
        assert!((corner[1] + corner[3] - 595.0).abs() < 1e-3);
        let centre = [start[0] + 5.0, start[1] + 5.0];
        assert_eq!(frame.hit(centre), Some((3, "start")));
        assert_eq!(frame.hit([799.0, 1.0]), None);
        // Hover restyles the button.
        let red = UiDraw::Rect {
            rect: start,
            color: [1.0, 0.0, 0.0, 1.0],
        };
        assert!(!frame.draws.contains(&red));
        let hovered = tree.layout([800.0, 600.0], 1.0, None, Some(centre), &rough_measure);
        assert!(hovered.draws.contains(&red));
        // Scaled panels double every rectangle.
        let scaled = tree.layout([1600.0, 1200.0], 2.0, None, None, &rough_measure);
        assert_eq!(scaled.rects[3][2], 400.0);
    }

    #[test]
    fn scripts_change_text_visibility_and_values() {
        let tree = tree();
        let mut state = DocumentState::default();
        state.texts.insert("title".into(), "Paused".into());
        state.shown.insert("quit".into(), false);
        state.values.insert("health".into(), 50.0);
        let frame = tree.layout([800.0, 600.0], 1.0, Some(&state), None, &rough_measure);
        let texts: Vec<&str> = frame
            .draws
            .iter()
            .filter_map(|draw| match draw {
                UiDraw::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Paused") && !texts.contains(&"Quit"));
        assert!(!frame.hits.iter().any(|(_, _, name)| name == "quit"));
        // A full progress bar fills its track.
        let inner = frame.rects[6];
        assert!(frame.draws.iter().any(|draw| matches!(
            draw,
            UiDraw::Rect { rect, color } if (rect[2] - (inner[2])).abs() < 1e-3
                && *color == [0.28, 0.6, 0.95, 1.0]
        )));
    }
}
