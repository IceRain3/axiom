//! Unity's UI (uGUI) graphics and controls on Canvas objects: **Image**,
//! **Raw Image**, **Text**, **Mask**, **Rect Mask 2D**, **Outline**,
//! **Shadow**, **Position As UV1**, **Selectable**, **Button**,
//! **Toggle**, **Toggle Group**, **Slider**, **Scrollbar**, **Scroll
//! Rect**, **Dropdown** and **Input Field**. Settings are authored data
//! (kept in [`crate::ui::UiComponents`]); [`WidgetRuntime`] holds what
//! changes while the game runs (values, hover and press states, typed
//! text) and turns pointer events into script calls.
use crate::events::{EventData, EventKind};
use crate::ui::{RectTransformSettings, UiComponents, UiLayout};
use crate::ui_state::LiveControls;
use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

fn color_ok(color: &[f32; 4]) -> bool {
    color.iter().all(|v| (0.0..=1.0).contains(v))
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && v.abs() <= 1e6)
}

/// A function a control calls on a scene object's scripts
/// (`target` None: the control's own object).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiCall {
    pub target: Option<u32>,
    pub function: String,
}

/// At most 16 calls of script function names (an empty name — a call
/// not filled in yet — does nothing).
fn calls_ok(calls: &[UiCall]) -> bool {
    calls.len() <= 16
        && calls.iter().all(|call| {
            call.function.len() <= 64
                && call
                    .function
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

// ------------------------------------------------------------ graphics

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageType {
    #[default]
    Simple,
    /// Nine-slice: the border (pixels of the image) keeps its size.
    Sliced,
    /// The image repeated at its size.
    Tiled,
    /// Partly drawn by `fill_amount`.
    Filled,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillMethod {
    #[default]
    Horizontal,
    Vertical,
    Radial360,
}

/// Where a round filling begins.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillOrigin {
    #[default]
    Top,
    Right,
    Bottom,
    Left,
}

/// Unity's Image: a sprite (or a plain colour) in its rectangle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImageSettings {
    pub sprite: String,
    pub color: [f32; 4],
    pub raycast_target: bool,
    pub image_type: ImageType,
    /// Sliced border in image pixels: left, right, top, bottom.
    pub border: [f32; 4],
    /// Image pixels per canvas unit (Sliced and Tiled).
    pub pixels_per_unit: f32,
    pub fill_method: FillMethod,
    /// Fill from the end (right, top or counter-clockwise).
    pub fill_reverse: bool,
    /// Of a round one.
    pub fill_origin: FillOrigin,
    pub fill_amount: f32,
    pub preserve_aspect: bool,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            sprite: String::new(),
            color: [1.0; 4],
            raycast_target: true,
            image_type: ImageType::Simple,
            border: [0.0; 4],
            pixels_per_unit: 100.0,
            fill_method: FillMethod::Horizontal,
            fill_reverse: false,
            fill_origin: FillOrigin::Top,
            fill_amount: 1.0,
            preserve_aspect: false,
        }
    }
}

impl ImageSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color)
                && self.sprite.len() <= 1024
                && self.border.iter().all(|v| (0.0..=10_000.0).contains(v))
                && (0.01..=100_000.0).contains(&self.pixels_per_unit)
                && (0.0..=1.0).contains(&self.fill_amount),
            "Image",
        )
    }
}

/// Unity's Raw Image: a texture with a UV rectangle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RawImageSettings {
    pub texture: String,
    pub color: [f32; 4],
    pub raycast_target: bool,
    /// x, y, width, height in texture coordinates.
    pub uv_rect: [f32; 4],
}

impl Default for RawImageSettings {
    fn default() -> Self {
        Self {
            texture: String::new(),
            color: [1.0; 4],
            raycast_target: true,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
        }
    }
}

impl RawImageSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.color)
                && self.texture.len() <= 1024
                && finite(&self.uv_rect)
                && self.uv_rect.iter().all(|v| v.abs() <= 1000.0),
            "Raw Image",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAnchor {
    #[default]
    UpperLeft,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

impl TextAnchor {
    /// (horizontal, vertical): 0 start, 1 centre, 2 end (top to bottom).
    pub fn split(self) -> (u8, u8) {
        let index = self as u8;
        (index % 3, index / 3)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HorizontalOverflow {
    #[default]
    Wrap,
    Overflow,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerticalOverflow {
    #[default]
    Truncate,
    Overflow,
}

/// Unity's Text (legacy UI text).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextSettings {
    pub text: String,
    /// A `.ttf` or `.otf` file of the project; empty: the bundled font.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
    pub font_size: f32,
    pub color: [f32; 4],
    pub alignment: TextAnchor,
    pub line_spacing: f32,
    pub horizontal_overflow: HorizontalOverflow,
    pub vertical_overflow: VerticalOverflow,
    /// Shrink (or grow) the font between `min_size` and `max_size` to fit.
    pub best_fit: bool,
    pub min_size: f32,
    pub max_size: f32,
    pub raycast_target: bool,
    /// `<b>`, `<i>`, `<color=#ff0000>` and `<size=30>` change what is in
    /// them. Texts that were made before that was known show them.
    #[serde(default = "no")]
    pub rich_text: bool,
    /// The sizes are those of whole lines, as in old files, not of the
    /// letters ([`crate::ui_text::renew`] changes them).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub line_sized: bool,
}

fn no() -> bool {
    false
}

impl Default for TextSettings {
    fn default() -> Self {
        Self {
            text: "New Text".into(),
            font: String::new(),
            font_size: 14.0,
            color: [0.2, 0.2, 0.2, 1.0],
            alignment: TextAnchor::UpperLeft,
            line_spacing: 1.0,
            horizontal_overflow: HorizontalOverflow::Wrap,
            vertical_overflow: VerticalOverflow::Truncate,
            best_fit: false,
            min_size: 10.0,
            max_size: 40.0,
            raycast_target: true,
            rich_text: true,
            line_sized: false,
        }
    }
}

impl TextSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.text.len() <= 16_384
                && self.font.len() <= 256
                && (1.0..=512.0).contains(&self.font_size)
                && color_ok(&self.color)
                && (0.1..=10.0).contains(&self.line_spacing)
                && (1.0..=512.0).contains(&self.min_size)
                && (1.0..=512.0).contains(&self.max_size)
                && self.min_size <= self.max_size,
            "Text",
        )
    }
}

/// Unity's Mask: children are drawn only inside this object's rectangle
/// (a rectangle here, not the image's shape).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaskSettings {
    pub show_mask_graphic: bool,
}

impl Default for MaskSettings {
    fn default() -> Self {
        Self {
            show_mask_graphic: true,
        }
    }
}

/// Unity's Rect Mask 2D: children are drawn only inside the rectangle
/// (shrunk by the padding).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RectMask2dSettings {
    /// Left, bottom, right, top (canvas units).
    pub padding: [f32; 4],
    /// Edge softness (stored; edges are hard).
    pub softness: [f32; 2],
}

impl RectMask2dSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            finite(&self.padding) && self.softness.iter().all(|v| (0.0..=10_000.0).contains(v)),
            "Rect Mask 2D",
        )
    }
}

/// Unity's Shadow and Outline: copies of the object's graphic behind it,
/// moved by the distance (Outline: in four directions).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShadowSettings {
    pub effect_color: [f32; 4],
    /// Canvas units: x right, y up.
    pub effect_distance: [f32; 2],
    /// Multiply by the graphic's own alpha.
    pub use_graphic_alpha: bool,
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            effect_color: [0.0, 0.0, 0.0, 0.5],
            effect_distance: [1.0, -1.0],
            use_graphic_alpha: true,
        }
    }
}

impl ShadowSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            color_ok(&self.effect_color) && self.effect_distance.iter().all(|v| v.abs() <= 600.0),
            "Shadow",
        )
    }
}

/// Unity's Position As UV1: vertex positions copied into the second UV
/// channel for custom shaders (stored; UI uses built-in shading).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PositionAsUv1Settings {}

// ------------------------------------------------------------ controls

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    None,
    /// The target graphic's colour follows the state.
    #[default]
    ColorTint,
}

/// Colours of a control's states (multiplied with the graphic's colour).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColorBlock {
    pub normal: [f32; 4],
    pub highlighted: [f32; 4],
    pub pressed: [f32; 4],
    pub selected: [f32; 4],
    pub disabled: [f32; 4],
    pub multiplier: f32,
}

impl Default for ColorBlock {
    fn default() -> Self {
        Self {
            normal: [1.0; 4],
            highlighted: [0.96, 0.96, 0.96, 1.0],
            pressed: [0.78, 0.78, 0.78, 1.0],
            selected: [0.96, 0.96, 0.96, 1.0],
            disabled: [0.78, 0.78, 0.78, 0.5],
            multiplier: 1.0,
        }
    }
}

/// Unity's Selectable: what every control shares.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SelectableSettings {
    pub interactable: bool,
    pub transition: Transition,
    /// The graphic tinted by the state (None: the object's own).
    pub target_graphic: Option<u32>,
    pub colors: ColorBlock,
}

impl Default for SelectableSettings {
    fn default() -> Self {
        Self {
            interactable: true,
            transition: Transition::ColorTint,
            target_graphic: None,
            colors: ColorBlock::default(),
        }
    }
}

impl SelectableSettings {
    pub fn validate(&self) -> Result<()> {
        let colors = &self.colors;
        check(
            [
                colors.normal,
                colors.highlighted,
                colors.pressed,
                colors.selected,
                colors.disabled,
            ]
            .iter()
            .all(color_ok)
                && (1.0..=5.0).contains(&colors.multiplier),
            "Selectable",
        )
    }
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ButtonSettings {
    pub selectable: SelectableSettings,
    /// Called (no argument) when clicked or submitted.
    pub on_click: Vec<UiCall>,
}

impl ButtonSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(calls_ok(&self.on_click), "Button")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToggleSettings {
    pub selectable: SelectableSettings,
    pub is_on: bool,
    /// The check mark: shown while on.
    pub graphic: Option<u32>,
    /// A Toggle Group object: one toggle of the group is on.
    pub group: Option<u32>,
    /// Called with the new value (true or false).
    pub on_value_changed: Vec<UiCall>,
}

impl Default for ToggleSettings {
    fn default() -> Self {
        Self {
            selectable: SelectableSettings::default(),
            is_on: true,
            graphic: None,
            group: None,
            on_value_changed: Vec::new(),
        }
    }
}

impl ToggleSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(calls_ok(&self.on_value_changed), "Toggle")
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ToggleGroupSettings {
    /// Clicking the toggle that is on turns it off.
    pub allow_switch_off: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    LeftToRight,
    RightToLeft,
    BottomToTop,
    TopToBottom,
}

impl Direction {
    pub(crate) fn vertical(self) -> bool {
        matches!(self, Direction::BottomToTop | Direction::TopToBottom)
    }

    pub(crate) fn reversed(self) -> bool {
        matches!(self, Direction::RightToLeft | Direction::TopToBottom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SliderSettings {
    pub selectable: SelectableSettings,
    /// Stretched from the start to the value.
    pub fill_rect: Option<u32>,
    /// Placed at the value.
    pub handle_rect: Option<u32>,
    pub direction: Direction,
    pub min_value: f32,
    pub max_value: f32,
    pub whole_numbers: bool,
    pub value: f32,
    /// Called with the new value.
    pub on_value_changed: Vec<UiCall>,
}

impl Default for SliderSettings {
    fn default() -> Self {
        Self {
            selectable: SelectableSettings::default(),
            fill_rect: None,
            handle_rect: None,
            direction: Direction::LeftToRight,
            min_value: 0.0,
            max_value: 1.0,
            whole_numbers: false,
            value: 0.0,
            on_value_changed: Vec::new(),
        }
    }
}

impl SliderSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(
            finite(&[self.min_value, self.max_value, self.value])
                && self.min_value < self.max_value
                && calls_ok(&self.on_value_changed),
            "Slider",
        )
    }

    pub fn clamp(&self, value: f32) -> f32 {
        let value = value.clamp(self.min_value, self.max_value);
        if self.whole_numbers {
            value.round()
        } else {
            value
        }
    }

    fn normalized(&self, value: f32) -> f32 {
        ((value - self.min_value) / (self.max_value - self.min_value)).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollbarSettings {
    pub selectable: SelectableSettings,
    pub handle_rect: Option<u32>,
    pub direction: Direction,
    /// Position 0..1.
    pub value: f32,
    /// Handle length 0..1 of the bar.
    pub size: f32,
    /// Steps (0: continuous, else 2..11).
    pub number_of_steps: u32,
    pub on_value_changed: Vec<UiCall>,
}

impl Default for ScrollbarSettings {
    fn default() -> Self {
        Self {
            selectable: SelectableSettings::default(),
            handle_rect: None,
            direction: Direction::LeftToRight,
            value: 0.0,
            size: 0.2,
            number_of_steps: 0,
            on_value_changed: Vec::new(),
        }
    }
}

impl ScrollbarSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(
            (0.0..=1.0).contains(&self.value)
                && (0.0..=1.0).contains(&self.size)
                && (self.number_of_steps == 0 || (2..=11).contains(&self.number_of_steps))
                && calls_ok(&self.on_value_changed),
            "Scrollbar",
        )
    }

    fn step(&self, value: f32) -> f32 {
        let value = value.clamp(0.0, 1.0);
        if self.number_of_steps >= 2 {
            let steps = (self.number_of_steps - 1) as f32;
            (value * steps).round() / steps
        } else {
            value
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovementType {
    Unrestricted,
    #[default]
    Elastic,
    Clamped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScrollRectSettings {
    /// The object moved by scrolling.
    pub content: Option<u32>,
    pub horizontal: bool,
    pub vertical: bool,
    pub movement_type: MovementType,
    pub elasticity: f32,
    pub inertia: bool,
    pub deceleration_rate: f32,
    pub scroll_sensitivity: f32,
    /// The visible window (None: the object itself).
    pub viewport: Option<u32>,
    pub horizontal_scrollbar: Option<u32>,
    pub vertical_scrollbar: Option<u32>,
    /// Called with the normalized position (vertical, 1 at the top).
    pub on_value_changed: Vec<UiCall>,
}

impl Default for ScrollRectSettings {
    fn default() -> Self {
        Self {
            content: None,
            horizontal: true,
            vertical: true,
            movement_type: MovementType::Elastic,
            elasticity: 0.1,
            inertia: true,
            deceleration_rate: 0.135,
            scroll_sensitivity: 1.0,
            viewport: None,
            horizontal_scrollbar: None,
            vertical_scrollbar: None,
            on_value_changed: Vec::new(),
        }
    }
}

impl ScrollRectSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.0..=10.0).contains(&self.elasticity)
                && (0.0..=1.0).contains(&self.deceleration_rate)
                && (0.0..=1000.0).contains(&self.scroll_sensitivity)
                && calls_ok(&self.on_value_changed),
            "Scroll Rect",
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DropdownSettings {
    pub selectable: SelectableSettings,
    /// A Text object showing the chosen option.
    pub caption_text: Option<u32>,
    pub options: Vec<String>,
    pub value: u32,
    /// Called with the chosen index.
    pub on_value_changed: Vec<UiCall>,
}

impl Default for DropdownSettings {
    fn default() -> Self {
        Self {
            selectable: SelectableSettings::default(),
            caption_text: None,
            options: vec!["Option A".into(), "Option B".into(), "Option C".into()],
            value: 0,
            on_value_changed: Vec::new(),
        }
    }
}

impl DropdownSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(
            self.options.len() <= 256
                && self.options.iter().all(|option| option.len() <= 256)
                && (self.options.is_empty() || (self.value as usize) < self.options.len())
                && calls_ok(&self.on_value_changed),
            "Dropdown",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentType {
    #[default]
    Standard,
    IntegerNumber,
    DecimalNumber,
    Alphanumeric,
    Password,
    Pin,
}

impl ContentType {
    /// Whether a typed character is kept.
    pub fn accepts(self, text: &str, character: char) -> bool {
        match self {
            ContentType::Standard | ContentType::Password => !character.is_control(),
            ContentType::IntegerNumber => {
                character.is_ascii_digit() || (character == '-' && text.is_empty())
            }
            ContentType::DecimalNumber => {
                character.is_ascii_digit()
                    || (character == '-' && text.is_empty())
                    || (character == '.' && !text.contains('.'))
            }
            ContentType::Alphanumeric => character.is_alphanumeric(),
            ContentType::Pin => character.is_ascii_digit(),
        }
    }

    pub fn hidden(self) -> bool {
        matches!(self, ContentType::Password | ContentType::Pin)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputFieldSettings {
    pub selectable: SelectableSettings,
    /// The Text object showing what is typed.
    pub text_component: Option<u32>,
    /// A Text object shown while empty.
    pub placeholder: Option<u32>,
    pub text: String,
    /// 0: no limit.
    pub character_limit: u32,
    pub content_type: ContentType,
    pub multi_line: bool,
    /// Called with the text on every change.
    pub on_value_changed: Vec<UiCall>,
    /// Called with the text when editing ends (Enter or a click away).
    pub on_end_edit: Vec<UiCall>,
}

impl Default for InputFieldSettings {
    fn default() -> Self {
        Self {
            selectable: SelectableSettings::default(),
            text_component: None,
            placeholder: None,
            text: String::new(),
            character_limit: 0,
            content_type: ContentType::Standard,
            multi_line: false,
            on_value_changed: Vec::new(),
            on_end_edit: Vec::new(),
        }
    }
}

impl InputFieldSettings {
    pub fn validate(&self) -> Result<()> {
        self.selectable.validate()?;
        check(
            self.text.len() <= 16_384
                && self.character_limit <= 16_384
                && calls_ok(&self.on_value_changed)
                && calls_ok(&self.on_end_edit),
            "Input Field",
        )
    }
}

/// Every object reference of the widget components (copies remap them).
pub(crate) fn remap_references(components: &mut UiComponents, map: &dyn Fn(u32) -> Option<u32>) {
    let remap = |id: &mut Option<u32>| {
        if let Some(value) = *id {
            *id = Some(map(value).unwrap_or(value));
        }
    };
    let calls = |calls: &mut Vec<UiCall>| {
        for call in calls {
            if let Some(value) = call.target {
                call.target = Some(map(value).unwrap_or(value));
            }
        }
    };
    for selectable in components.selectables.values_mut() {
        remap(&mut selectable.target_graphic);
    }
    for button in components.buttons.values_mut() {
        remap(&mut button.selectable.target_graphic);
        calls(&mut button.on_click);
    }
    for toggle in components.toggles.values_mut() {
        remap(&mut toggle.selectable.target_graphic);
        remap(&mut toggle.graphic);
        remap(&mut toggle.group);
        calls(&mut toggle.on_value_changed);
    }
    for slider in components.sliders.values_mut() {
        remap(&mut slider.selectable.target_graphic);
        remap(&mut slider.fill_rect);
        remap(&mut slider.handle_rect);
        calls(&mut slider.on_value_changed);
    }
    for bar in components.scrollbars.values_mut() {
        remap(&mut bar.selectable.target_graphic);
        remap(&mut bar.handle_rect);
        calls(&mut bar.on_value_changed);
    }
    for scroll in components.scroll_rects.values_mut() {
        remap(&mut scroll.content);
        remap(&mut scroll.viewport);
        remap(&mut scroll.horizontal_scrollbar);
        remap(&mut scroll.vertical_scrollbar);
        calls(&mut scroll.on_value_changed);
    }
    for dropdown in components.dropdowns.values_mut() {
        remap(&mut dropdown.selectable.target_graphic);
        remap(&mut dropdown.caption_text);
        calls(&mut dropdown.on_value_changed);
    }
    for field in components.input_fields.values_mut() {
        remap(&mut field.selectable.target_graphic);
        remap(&mut field.text_component);
        remap(&mut field.placeholder);
        calls(&mut field.on_value_changed);
        calls(&mut field.on_end_edit);
    }
}

// ------------------------------------------------------------ runtime

/// The selectable part of a control on `node`, if it has one.
pub fn selectable(components: &UiComponents, node: u32) -> Option<&SelectableSettings> {
    components
        .selectables
        .get(&node)
        .or_else(|| components.buttons.get(&node).map(|b| &b.selectable))
        .or_else(|| components.toggles.get(&node).map(|t| &t.selectable))
        .or_else(|| components.sliders.get(&node).map(|s| &s.selectable))
        .or_else(|| components.scrollbars.get(&node).map(|s| &s.selectable))
        .or_else(|| components.dropdowns.get(&node).map(|d| &d.selectable))
        .or_else(|| components.input_fields.get(&node).map(|f| &f.selectable))
}

/// [`selectable`], to be changed.
pub fn selectable_mut(components: &mut UiComponents, node: u32) -> Option<&mut SelectableSettings> {
    let ui = components;
    if let Some(selectable) = ui.selectables.get_mut(&node) {
        return Some(selectable);
    }
    if let Some(button) = ui.buttons.get_mut(&node) {
        return Some(&mut button.selectable);
    }
    if let Some(toggle) = ui.toggles.get_mut(&node) {
        return Some(&mut toggle.selectable);
    }
    if let Some(slider) = ui.sliders.get_mut(&node) {
        return Some(&mut slider.selectable);
    }
    if let Some(bar) = ui.scrollbars.get_mut(&node) {
        return Some(&mut bar.selectable);
    }
    if let Some(dropdown) = ui.dropdowns.get_mut(&node) {
        return Some(&mut dropdown.selectable);
    }
    let field = ui.input_fields.get_mut(&node)?;
    Some(&mut field.selectable)
}

/// A value a control reports to scripts.
#[derive(Debug, Clone, PartialEq)]
pub enum WidgetValue {
    None,
    Flag(bool),
    Number(f32),
    Text(String),
}

/// A control's call for the scripts.
#[derive(Debug, Clone, PartialEq)]
pub struct WidgetCall {
    /// The control itself.
    pub source: u32,
    /// Whose scripts are called.
    pub node: u32,
    pub function: String,
    pub value: WidgetValue,
}

/// What changes while the game runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WidgetRuntime {
    /// Toggle states.
    pub toggles: BTreeMap<u32, bool>,
    /// Slider values.
    pub sliders: BTreeMap<u32, f32>,
    /// Scrollbar values.
    pub scrollbars: BTreeMap<u32, f32>,
    /// Scroll Rect content offsets (canvas units, x right, y up).
    pub scrolls: BTreeMap<u32, [f32; 2]>,
    /// Dropdown values.
    pub dropdowns: BTreeMap<u32, u32>,
    /// The dropdown whose list is open.
    pub open_dropdown: Option<u32>,
    /// How many options of the open list are above its upper edge.
    pub(crate) list_scroll: f32,
    /// Where the bar of the list is held, from the upper end of its handle.
    list_grab: Option<f32>,
    /// Input Field texts.
    pub inputs: BTreeMap<u32, String>,
    /// The Input Field being typed into.
    pub focused: Option<u32>,
    pub caret: crate::ui_edit::Caret,
    pub(crate) caret_request: Option<crate::ui_edit::CaretRequest>,
    pub(crate) copied: Option<String>,
    /// The control keys and gamepads act on (the Event System's selected
    /// object).
    pub selected: Option<u32>,
    /// Texts set by scripts (Text objects).
    pub texts: BTreeMap<u32, String>,
    hovered: BTreeSet<u32>,
    pressed: BTreeSet<u32>,
    calls: Vec<WidgetCall>,
    /// Scroll Rects being dragged, and content velocities (canvas units
    /// per second) for inertia.
    scroll_drags: BTreeSet<u32>,
    scroll_velocity: BTreeMap<u32, [f32; 2]>,
    /// What Scroll Rects gave their bars: the value and how long the handle
    /// is.
    bars: BTreeMap<u32, [f32; 2]>,
}

/// Unity's rubber band: how far content moves past its edge when dragged
/// `overstretch` beyond it in a view of `size`.
fn rubber(overstretch: f32, size: f32) -> f32 {
    let size = size.max(1.0);
    (1.0 - 1.0 / (overstretch.abs() * 0.55 / size + 1.0)) * size * overstretch.signum()
}

/// The visual state of a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidgetState {
    Normal,
    Highlighted,
    Pressed,
    Selected,
    Disabled,
}

impl WidgetRuntime {
    pub fn new(components: &UiComponents) -> Self {
        let mut runtime = Self::default();
        runtime.reset(components);
        runtime
    }

    pub fn reset(&mut self, components: &UiComponents) {
        *self = Self {
            toggles: components
                .toggles
                .iter()
                .map(|(id, toggle)| (*id, toggle.is_on))
                .collect(),
            sliders: components
                .sliders
                .iter()
                .map(|(id, slider)| (*id, slider.clamp(slider.value)))
                .collect(),
            scrollbars: components
                .scrollbars
                .iter()
                .map(|(id, bar)| (*id, bar.value))
                .collect(),
            dropdowns: components
                .dropdowns
                .iter()
                .map(|(id, dropdown)| (*id, dropdown.value))
                .collect(),
            inputs: components
                .input_fields
                .iter()
                .map(|(id, field)| (*id, field.text.clone()))
                .collect(),
            ..Self::default()
        };
    }

    /// Everything but the texts of scripts, which may be many.
    #[cfg(feature = "render")]
    pub(crate) fn without_texts(&self) -> Self {
        Self {
            texts: BTreeMap::new(),
            toggles: self.toggles.clone(),
            sliders: self.sliders.clone(),
            scrollbars: self.scrollbars.clone(),
            scrolls: self.scrolls.clone(),
            dropdowns: self.dropdowns.clone(),
            open_dropdown: self.open_dropdown,
            list_scroll: self.list_scroll,
            list_grab: self.list_grab,
            inputs: self.inputs.clone(),
            focused: self.focused,
            caret: self.caret.clone(),
            caret_request: self.caret_request,
            copied: self.copied.clone(),
            selected: self.selected,
            hovered: self.hovered.clone(),
            pressed: self.pressed.clone(),
            calls: self.calls.clone(),
            scroll_drags: self.scroll_drags.clone(),
            scroll_velocity: self.scroll_velocity.clone(),
            bars: self.bars.clone(),
        }
    }

    /// Forget the objects `gone` accepts.
    pub fn forget(&mut self, gone: impl Fn(u32) -> bool) {
        self.toggles.retain(|id, _| !gone(*id));
        self.sliders.retain(|id, _| !gone(*id));
        self.scrollbars.retain(|id, _| !gone(*id));
        self.scrolls.retain(|id, _| !gone(*id));
        self.dropdowns.retain(|id, _| !gone(*id));
        self.inputs.retain(|id, _| !gone(*id));
        self.texts.retain(|id, _| !gone(*id));
        self.hovered.retain(|id| !gone(*id));
        self.pressed.retain(|id| !gone(*id));
        self.scroll_drags.retain(|id| !gone(*id));
        self.scroll_velocity.retain(|id, _| !gone(*id));
        self.bars.retain(|id, _| !gone(*id));
        self.open_dropdown = self.open_dropdown.filter(|id| !gone(*id));
        self.focused = self.focused.filter(|id| !gone(*id));
        self.selected = self.selected.filter(|id| !gone(*id));
    }

    /// Authored values again for the objects `filter` accepts.
    pub fn restart_where(&mut self, components: &UiComponents, filter: impl Fn(u32) -> bool) {
        let fresh = Self::new(components);
        fn restore<T: Clone>(
            values: &mut BTreeMap<u32, T>,
            fresh: BTreeMap<u32, T>,
            filter: &impl Fn(u32) -> bool,
        ) {
            values.retain(|id, _| !filter(*id));
            values.extend(fresh.into_iter().filter(|(id, _)| filter(*id)));
        }
        restore(&mut self.toggles, fresh.toggles, &filter);
        restore(&mut self.sliders, fresh.sliders, &filter);
        restore(&mut self.scrollbars, fresh.scrollbars, &filter);
        restore(&mut self.scrolls, fresh.scrolls, &filter);
        restore(&mut self.dropdowns, fresh.dropdowns, &filter);
        restore(&mut self.inputs, fresh.inputs, &filter);
        restore(&mut self.texts, fresh.texts, &filter);
    }

    /// Whether a control on `node` takes this pointer event.
    pub fn handles(components: &UiComponents, node: u32, kind: EventKind) -> bool {
        use EventKind::*;
        let pointer = matches!(kind, PointerEnter | PointerExit | PointerDown | PointerUp);
        if components.buttons.contains_key(&node) || components.selectables.contains_key(&node) {
            return pointer || matches!(kind, PointerClick | Submit);
        }
        if components.toggles.contains_key(&node) || components.dropdowns.contains_key(&node) {
            return pointer || matches!(kind, PointerClick | Submit);
        }
        if components.input_fields.contains_key(&node) {
            return pointer || matches!(kind, PointerClick | Submit | BeginDrag | Drag);
        }
        if components.sliders.contains_key(&node) || components.scrollbars.contains_key(&node) {
            return pointer || matches!(kind, InitializePotentialDrag | BeginDrag | Drag | EndDrag);
        }
        if components.scroll_rects.contains_key(&node) {
            return matches!(
                kind,
                BeginDrag | Drag | EndDrag | Scroll | InitializePotentialDrag
            );
        }
        false
    }

    pub fn state(&self, components: &UiComponents, node: u32, interactable: bool) -> WidgetState {
        let enabled = interactable && selectable(components, node).is_some_and(|s| s.interactable);
        if !enabled {
            WidgetState::Disabled
        } else if self.pressed.contains(&node) {
            WidgetState::Pressed
        } else if self.hovered.contains(&node) {
            WidgetState::Highlighted
        } else if [self.focused, self.open_dropdown, self.selected].contains(&Some(node)) {
            WidgetState::Selected
        } else {
            WidgetState::Normal
        }
    }

    /// The tint a control's state puts on `graphic` (the node whose
    /// colour is drawn).
    pub fn tint(&self, components: &UiComponents, layout: &UiLayout, graphic: u32) -> [f32; 4] {
        let tints = self.tints(components, layout);
        tints.get(&graphic).copied().unwrap_or([1.0; 4])
    }

    /// The tints of all graphics that have one.
    pub(crate) fn tints(
        &self,
        components: &UiComponents,
        layout: &UiLayout,
    ) -> BTreeMap<u32, [f32; 4]> {
        let mut tints = BTreeMap::new();
        let ui = components;
        let controls = (ui.selectables.keys())
            .chain(ui.buttons.keys())
            .chain(ui.toggles.keys())
            .chain(ui.sliders.keys())
            .chain(ui.scrollbars.keys())
            .chain(ui.dropdowns.keys())
            .chain(ui.input_fields.keys());
        let controls: BTreeSet<u32> = controls.copied().collect();
        for node in controls {
            let (Some(rect), Some(selectable)) =
                (layout.rects.get(&node), selectable(components, node))
            else {
                continue;
            };
            let graphic = selectable.target_graphic.unwrap_or(node);
            if selectable.transition != Transition::ColorTint || tints.contains_key(&graphic) {
                continue;
            }
            let colors = &selectable.colors;
            let color = match self.state(components, node, rect.interactable) {
                WidgetState::Normal => colors.normal,
                WidgetState::Highlighted => colors.highlighted,
                WidgetState::Pressed => colors.pressed,
                WidgetState::Selected => colors.selected,
                WidgetState::Disabled => colors.disabled,
            };
            tints.insert(graphic, color.map(|v| (v * colors.multiplier).min(1.0)));
        }
        tints
    }

    fn push(&mut self, node: u32, calls: &[UiCall], value: WidgetValue) {
        for call in calls.iter().filter(|call| !call.function.is_empty()) {
            if self.calls.len() < 256 {
                self.calls.push(WidgetCall {
                    source: node,
                    node: call.target.unwrap_or(node),
                    function: call.function.clone(),
                    value: value.clone(),
                });
            }
        }
    }

    /// Calls for the scripts since the last take.
    pub fn take_calls(&mut self) -> Vec<WidgetCall> {
        std::mem::take(&mut self.calls)
    }

    /// Set a Toggle (with its group's rules); returns whether it changed.
    pub fn set_toggle(&mut self, components: &UiComponents, node: u32, on: bool) -> bool {
        let Some(toggle) = components.toggles.get(&node) else {
            return false;
        };
        let current = self.toggles.get(&node).copied().unwrap_or(toggle.is_on);
        let group = toggle.group.and_then(|group| {
            components
                .toggle_groups
                .get(&group)
                .map(|settings| (group, settings))
        });
        if !on && current {
            if let Some((_, settings)) = group {
                if !settings.allow_switch_off {
                    return false;
                }
            }
        }
        if on == current {
            return false;
        }
        self.toggles.insert(node, on);
        self.push(node, &toggle.on_value_changed, WidgetValue::Flag(on));
        if on {
            if let Some((group, _)) = group {
                // The others of the group go off.
                let others: Vec<u32> = components
                    .toggles
                    .iter()
                    .filter(|(id, other)| **id != node && other.group == Some(group))
                    .map(|(id, _)| *id)
                    .collect();
                for other in others {
                    if self.toggles.get(&other).copied().unwrap_or(false) {
                        self.toggles.insert(other, false);
                        let calls = components.toggles[&other].on_value_changed.clone();
                        self.push(other, &calls, WidgetValue::Flag(false));
                    }
                }
            }
        }
        true
    }

    pub fn set_slider(&mut self, components: &UiComponents, node: u32, value: f32) -> bool {
        let Some(slider) = components.sliders.get(&node) else {
            return false;
        };
        let value = slider.clamp(value);
        if self.sliders.get(&node) == Some(&value) {
            return false;
        }
        self.sliders.insert(node, value);
        self.push(node, &slider.on_value_changed, WidgetValue::Number(value));
        true
    }

    pub fn set_scrollbar(&mut self, components: &UiComponents, node: u32, value: f32) -> bool {
        let Some(bar) = components.scrollbars.get(&node) else {
            return false;
        };
        let value = bar.step(value);
        if self.scrollbars.get(&node) == Some(&value) {
            return false;
        }
        self.scrollbars.insert(node, value);
        self.push(node, &bar.on_value_changed, WidgetValue::Number(value));
        true
    }

    pub fn set_dropdown(&mut self, components: &UiComponents, node: u32, value: u32) -> bool {
        let Some(dropdown) = components.dropdowns.get(&node) else {
            return false;
        };
        if dropdown.options.is_empty() {
            return false;
        }
        let value = value.min(dropdown.options.len() as u32 - 1);
        if self.dropdowns.get(&node) == Some(&value) {
            return false;
        }
        self.dropdowns.insert(node, value);
        self.push(
            node,
            &dropdown.on_value_changed,
            WidgetValue::Number(value as f32),
        );
        true
    }

    pub fn set_input(&mut self, components: &UiComponents, node: u32, text: &str) -> bool {
        let Some(field) = components.input_fields.get(&node) else {
            return false;
        };
        let mut kept = String::new();
        for character in text.chars() {
            if field.character_limit > 0 && kept.chars().count() >= field.character_limit as usize {
                break;
            }
            if (character == '\n' && field.multi_line)
                || field.content_type.accepts(&kept, character)
            {
                kept.push(character);
            }
        }
        if self.inputs.get(&node) == Some(&kept) {
            return false;
        }
        self.inputs.insert(node, kept.clone());
        self.push(node, &field.on_value_changed, WidgetValue::Text(kept));
        true
    }

    /// End typing into the focused field (Enter or a click elsewhere).
    pub fn end_edit(&mut self, components: &UiComponents) {
        if let Some(node) = self.focused.take() {
            if let Some(field) = components.input_fields.get(&node) {
                let text = self.inputs.get(&node).cloned().unwrap_or_default();
                self.push(node, &field.on_end_edit, WidgetValue::Text(text));
            }
        }
    }

    /// Typed text for the focused Input Field: characters, then
    /// `backspaces` deletions, then Enter (`submit`).
    pub fn type_text(
        &mut self,
        components: &UiComponents,
        text: &str,
        backspaces: u32,
        submit: bool,
    ) {
        use crate::ui_edit::TextEdit;
        for _ in 0..backspaces.min(4096) {
            self.edit(components, &TextEdit::Backspace);
        }
        if !text.is_empty() {
            self.edit(components, &TextEdit::Insert(text.to_owned()));
        }
        if submit {
            self.edit(components, &TextEdit::Submit);
        }
    }

    /// A pointer event on a control.
    pub fn event(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        node: u32,
        data: &EventData,
    ) {
        use EventKind::*;
        let interactable = layout.rects.get(&node).is_none_or(|rect| rect.interactable)
            && selectable(components, node).is_none_or(|s| s.interactable);
        match data.kind {
            PointerEnter => {
                self.hovered.insert(node);
            }
            PointerExit => {
                self.hovered.remove(&node);
            }
            PointerUp => {
                self.pressed.remove(&node);
            }
            _ => {}
        }
        if !interactable {
            return;
        }
        match data.kind {
            PointerDown => {
                self.pressed.insert(node);
                if self.focused.is_some_and(|focused| focused != node) {
                    self.end_edit(components);
                }
                if self.open_dropdown.is_some_and(|open| open != node) {
                    self.open_dropdown = None;
                }
                self.drag_value(components, layout, node, data.position);
                if components.input_fields.contains_key(&node) {
                    self.focus(components, node);
                    self.caret_request = Some(crate::ui_edit::CaretRequest {
                        node,
                        point: data.position,
                        select: false,
                    });
                }
            }
            PointerClick | Submit => {
                if let Some(button) = components.buttons.get(&node) {
                    let calls = button.on_click.clone();
                    self.push(node, &calls, WidgetValue::None);
                }
                if components.toggles.contains_key(&node) {
                    let on = self.toggles.get(&node).copied().unwrap_or(false);
                    self.set_toggle(components, node, !on);
                }
                if components.dropdowns.contains_key(&node) {
                    let list = self.dropdown_list(components, layout);
                    if self.open_dropdown != Some(node) {
                        self.open_list(components, layout, node);
                    } else if data.kind == Submit
                        || !list.is_some_and(|list| inside(list.frame, data.position))
                    {
                        self.open_dropdown = None;
                    }
                }
                if components.input_fields.contains_key(&node) {
                    self.focus(components, node);
                }
            }
            EndDrag => {
                self.scroll_drags.remove(&node);
            }
            InitializePotentialDrag | BeginDrag | Drag => {
                if components.input_fields.contains_key(&node) {
                    self.caret_request = Some(crate::ui_edit::CaretRequest {
                        node,
                        point: data.position,
                        select: true,
                    });
                }
                self.drag_value(components, layout, node, data.position);
                if let Some(scroll) = components.scroll_rects.get(&node) {
                    // A press stops the content; dragging holds it.
                    if data.kind != Drag {
                        self.scroll_velocity.remove(&node);
                    }
                    if data.kind == BeginDrag {
                        self.scroll_drags.insert(node);
                    }
                    if data.kind == Drag {
                        let scale = layout
                            .rects
                            .get(&node)
                            .and_then(|rect| {
                                layout
                                    .canvases
                                    .iter()
                                    .find(|canvas| canvas.node == rect.canvas)
                            })
                            .map_or(1.0, |canvas| canvas.scale.max(1e-4));
                        let delta = [data.delta[0] / scale, -data.delta[1] / scale];
                        self.scroll_drags.insert(node);
                        let before = self.scrolls.get(&node).copied().unwrap_or([0.0; 2]);
                        self.scroll_by(components, layout, node, scroll, delta, true);
                        // Velocity from this frame's movement, smoothed.
                        let after = self.scrolls.get(&node).copied().unwrap_or([0.0; 2]);
                        let dt = crate::FIXED_DT as f32;
                        let velocity = self.scroll_velocity.entry(node).or_insert([0.0; 2]);
                        for axis in 0..2 {
                            let now = (after[axis] - before[axis]) / dt;
                            velocity[axis] += (now - velocity[axis]) * 0.5;
                        }
                    }
                }
            }
            Scroll => {
                if let Some(scroll) = components.scroll_rects.get(&node) {
                    let lines = data.scroll * scroll.scroll_sensitivity * 20.0;
                    // The wheel scrolls the content down (towards its end).
                    let delta = if scroll.vertical {
                        [0.0, -lines]
                    } else {
                        [lines, 0.0]
                    };
                    self.scroll_velocity.remove(&node);
                    self.scroll_by(components, layout, node, scroll, delta, false);
                }
            }
            _ => {}
        }
    }

    /// Slider / scrollbar value under the pointer (screen pixels).
    fn drag_value(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        node: u32,
        point: [f32; 2],
    ) {
        let Some([x, y, w, h]) = layout
            .rects
            .get(&node)
            .and_then(|rect| rect.screen_bounds())
        else {
            return;
        };
        let along = |direction: Direction| {
            let t = if direction.vertical() {
                1.0 - (point[1] - y) / h.max(1e-4)
            } else {
                (point[0] - x) / w.max(1e-4)
            };
            let t = t.clamp(0.0, 1.0);
            if direction.reversed() {
                1.0 - t
            } else {
                t
            }
        };
        if let Some(slider) = components.sliders.get(&node) {
            let t = along(slider.direction);
            let value = slider.min_value + t * (slider.max_value - slider.min_value);
            self.set_slider(components, node, value);
        }
        if let Some(bar) = components.scrollbars.get(&node) {
            // The handle's centre follows the pointer.
            let size = self.bar_size(node, bar);
            let t = ((along(bar.direction) - size / 2.0) / (1.0 - size).max(1e-4)).clamp(0.0, 1.0);
            self.set_scrollbar(components, node, t);
        }
    }

    /// The inverse of [`rubber`].
    fn unrubber(stretched: f32, size: f32) -> f32 {
        let size = size.max(1.0);
        let ratio = (stretched.abs() / size).min(0.999);
        (1.0 / (1.0 - ratio) - 1.0) / 0.55 * size * stretched.signum()
    }

    /// The viewport's size (canvas units).
    fn view_size(layout: &UiLayout, scroll: &ScrollRectSettings, node: u32) -> [f32; 2] {
        layout
            .rects
            .get(&scroll.viewport.unwrap_or(node))
            .map_or([100.0; 2], |rect| rect.size)
    }

    /// Advance Scroll Rects that are not dragged by `dt` seconds: elastic
    /// content springs back inside (within about `elasticity` seconds),
    /// and with inertia content keeps moving, slowing by
    /// `deceleration_rate` per second.
    pub fn tick(&mut self, components: &UiComponents, layout: &UiLayout, dt: f32) {
        let all: Vec<u32> = components.scroll_rects.keys().copied().collect();
        self.tick_of(components, &all, layout, dt);
    }

    pub(crate) fn tick_of(
        &mut self,
        components: &UiComponents,
        scroll_rects: &[u32],
        layout: &UiLayout,
        dt: f32,
    ) {
        self.blink(components, dt);
        for &node in scroll_rects {
            let Some(scroll) = components.scroll_rects.get(&node) else {
                continue;
            };
            self.follow_bars(components, layout, scroll, node);
            if self.scroll_drags.contains(&node) {
                continue;
            }
            let room = Self::scroll_room(layout, scroll, node).unwrap_or([0.0; 2]);
            let bounds = [[-room[0], 0.0], [0.0, room[1]]];
            let offset = self.scrolls.get(&node).copied().unwrap_or([0.0; 2]);
            let mut velocity = self.scroll_velocity.get(&node).copied().unwrap_or([0.0; 2]);
            let mut delta = [0.0_f32; 2];
            for axis in 0..2 {
                let [low, high] = bounds[axis];
                let edge = offset[axis].clamp(low, high);
                if scroll.movement_type == MovementType::Elastic && offset[axis] != edge {
                    // Spring back: most of the way in `elasticity` seconds.
                    let rate = 1.0 - (-4.0 * dt / scroll.elasticity.max(0.01)).exp();
                    let back = (edge - offset[axis]) * rate;
                    delta[axis] = if (edge - offset[axis] - back).abs() < 0.1 {
                        edge - offset[axis]
                    } else {
                        back
                    };
                    velocity[axis] = 0.0;
                } else if scroll.inertia {
                    velocity[axis] *= scroll.deceleration_rate.clamp(0.0, 1.0).powf(dt);
                    if velocity[axis].abs() < 1.0 {
                        velocity[axis] = 0.0;
                    }
                    delta[axis] = velocity[axis] * dt;
                } else {
                    velocity[axis] = 0.0;
                }
            }
            if velocity == [0.0; 2] {
                self.scroll_velocity.remove(&node);
            } else {
                self.scroll_velocity.insert(node, velocity);
            }
            if delta != [0.0; 2] {
                self.scroll_by(components, layout, node, scroll, delta, false);
                // Inertia stops at a clamped edge.
                let after = self.scrolls.get(&node).copied().unwrap_or(offset);
                if let Some(velocity) = self.scroll_velocity.get_mut(&node) {
                    for axis in 0..2 {
                        if after[axis] == offset[axis] {
                            velocity[axis] = 0.0;
                        }
                    }
                }
            }
        }
    }

    /// A bar that was moved scrolls the content; otherwise it shows where the
    /// content is, and its handle how much of it is seen.
    fn follow_bars(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        scroll: &ScrollRectSettings,
        node: u32,
    ) {
        let own = [scroll.horizontal_scrollbar, scroll.vertical_scrollbar];
        if own == [None; 2] {
            return;
        }
        let Some(room) = Self::scroll_room(layout, scroll, node) else {
            return;
        };
        let view = Self::view_size(layout, scroll, node);
        for (axis, bar) in own.into_iter().enumerate() {
            let Some(bar) = bar.filter(|bar| components.scrollbars.contains_key(bar)) else {
                continue;
            };
            let offset = self.scrolls.get(&node).copied().unwrap_or([0.0; 2]);
            let share = match room[axis] > 0.0 {
                true => offset[axis].abs() / room[axis],
                false => 0.0,
            };
            // The upper end of a vertical one is 1.
            let shown = if axis == 1 { 1.0 - share } else { share }.clamp(0.0, 1.0);
            let long = (view[axis] / (view[axis] + room[axis]).max(1e-3)).clamp(0.05, 1.0);
            let now = self.scrollbars.get(&bar).copied();
            let given = self.bars.get(&bar).map(|[value, _]| *value);
            if let (Some(now), Some(given)) = (now, given) {
                if now != given && now != shown {
                    let share = if axis == 1 { 1.0 - now } else { now };
                    let sign = if axis == 1 { 1.0 } else { -1.0 };
                    let mut to = offset;
                    to[axis] = sign * share * room[axis];
                    self.scroll_velocity.remove(&node);
                    self.scrolls.insert(node, to);
                    let calls = scroll.on_value_changed.clone();
                    self.push(node, &calls, WidgetValue::Number(now));
                    self.bars.insert(bar, [now, long]);
                    continue;
                }
            }
            if self.bars.get(&bar) != Some(&[shown, long]) || now != Some(shown) {
                self.scrollbars.insert(bar, shown);
                self.bars.insert(bar, [shown, long]);
            }
        }
    }

    /// How long the handle of a bar is, of all of it.
    fn bar_size(&self, node: u32, bar: &ScrollbarSettings) -> f32 {
        let own = self.bars.get(&node).map_or(bar.size, |[_, size]| *size);
        own.clamp(0.0, 1.0)
    }

    /// How far content can move: (content size − viewport size), ≥ 0.
    fn scroll_room(layout: &UiLayout, scroll: &ScrollRectSettings, node: u32) -> Option<[f32; 2]> {
        let content = layout.rects.get(&scroll.content?)?;
        let viewport = layout.rects.get(&scroll.viewport.unwrap_or(node))?;
        Some([
            (content.size[0] - viewport.size[0]).max(0.0),
            (content.size[1] - viewport.size[1]).max(0.0),
        ])
    }

    fn scroll_by(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        node: u32,
        scroll: &ScrollRectSettings,
        delta: [f32; 2],
        dragged: bool,
    ) {
        let room = Self::scroll_room(layout, scroll, node).unwrap_or([0.0; 2]);
        let view = Self::view_size(layout, scroll, node);
        let mut offset = self.scrolls.get(&node).copied().unwrap_or([0.0; 2]);
        // Content moves left (negative x) and up (positive y).
        let bounds = [[-room[0], 0.0], [0.0, room[1]]];
        let moves = [scroll.horizontal, scroll.vertical];
        for axis in 0..2 {
            if !moves[axis] {
                continue;
            }
            let [low, high] = bounds[axis];
            let mut next = offset[axis] + delta[axis];
            match scroll.movement_type {
                MovementType::Unrestricted => {}
                MovementType::Clamped => next = next.clamp(low, high),
                // Dragged past an edge the content stretches like a rubber
                // band (springing back in `tick`); otherwise it stops there.
                MovementType::Elastic if dragged => {
                    let inside = next.clamp(low, high);
                    if next != inside {
                        // Undo the band of the current position, add the
                        // drag, band again.
                        let current = offset[axis];
                        let edge = current.clamp(low, high);
                        let raw = if current == edge {
                            current
                        } else {
                            edge + Self::unrubber(current - edge, view[axis])
                        };
                        let stretched = raw + delta[axis] - inside;
                        next = inside + rubber(stretched, view[axis]);
                    }
                }
                MovementType::Elastic => {
                    let current = offset[axis];
                    if (low..=high).contains(&current) {
                        next = next.clamp(low, high);
                    }
                }
            }
            offset[axis] = next;
        }
        if self.scrolls.get(&node) == Some(&offset) {
            return;
        }
        self.scrolls.insert(node, offset);
        let vertical = if room[1] > 0.0 {
            1.0 - offset[1] / room[1]
        } else {
            1.0
        };
        let horizontal = if room[0] > 0.0 {
            -offset[0] / room[0]
        } else {
            0.0
        };
        if let Some(bar) = scroll.vertical_scrollbar {
            self.scrollbars.insert(bar, vertical.clamp(0.0, 1.0));
        }
        if let Some(bar) = scroll.horizontal_scrollbar {
            self.scrollbars.insert(bar, horizontal.clamp(0.0, 1.0));
        }
        let calls = scroll.on_value_changed.clone();
        self.push(node, &calls, WidgetValue::Number(vertical));
        let _ = components;
    }

    /// The open list, if there is one.
    pub fn dropdown_list(
        &self,
        components: &UiComponents,
        layout: &UiLayout,
    ) -> Option<DropdownList> {
        dropdown_list(components, layout, self.open_dropdown?, self.list_scroll)
    }

    /// Open a list with the chosen option in its middle.
    fn open_list(&mut self, components: &UiComponents, layout: &UiLayout, node: u32) {
        self.open_dropdown = Some(node);
        (self.list_scroll, self.list_grab) = (0.0, None);
        if let Some(list) = self.dropdown_list(components, layout) {
            let value = self.dropdowns.get(&node).copied().unwrap_or(0) as f32;
            self.list_scroll = (value + 0.5 - list.shown * 0.5).clamp(0.0, list.room);
        }
    }

    /// Keep the chosen option of the open list in sight.
    pub(crate) fn show_chosen(&mut self, components: &UiComponents, layout: &UiLayout) {
        let Some(list) = self.dropdown_list(components, layout) else {
            return;
        };
        let value = self.dropdowns.get(&list.node).copied().unwrap_or(0) as f32;
        let last = (value + 1.0 - list.shown).max(0.0);
        self.list_scroll = self.list_scroll.clamp(last, value.max(last)).min(list.room);
    }

    /// Whether the pointer is over the open list.
    pub(crate) fn over_list(
        &self,
        components: &UiComponents,
        layout: &UiLayout,
        point: [f32; 2],
    ) -> Option<u32> {
        let list = self.dropdown_list(components, layout)?;
        inside(list.frame, point).then_some(list.node)
    }

    /// The wheel over the open list, and its bar while it is held.
    pub(crate) fn scroll_list(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        lines: f32,
        held: Option<[f32; 2]>,
    ) {
        if held.is_none() {
            self.list_grab = None;
        }
        let Some(list) = self.dropdown_list(components, layout) else {
            return;
        };
        let mut to = self.list_scroll.clamp(0.0, list.room) - lines;
        if let (Some(grab), Some(point), Some(bar)) = (self.list_grab, held, list.bar) {
            let way = (bar.track[3] - bar.handle[3]).max(1e-3);
            to = (point[1] - grab - bar.track[1]) / way * list.room;
        }
        let to = to.clamp(0.0, list.room);
        if to != self.list_scroll {
            self.list_scroll = to;
        }
    }

    /// A press while a list is open (screen pixels): picks an option, takes
    /// the bar or closes the list. Returns whether the press was taken.
    pub fn dropdown_click(
        &mut self,
        components: &UiComponents,
        layout: &UiLayout,
        point: [f32; 2],
    ) -> bool {
        let Some(node) = self.open_dropdown else {
            return false;
        };
        let list = self.dropdown_list(components, layout);
        if let Some(bar) = list.as_ref().and_then(|list| list.bar) {
            if inside(bar.track, point) {
                let at = point[1] - bar.handle[1];
                // Beside the handle: its middle goes there.
                self.list_grab = Some(match inside(bar.handle, point) {
                    true => at,
                    false => bar.handle[3] * 0.5,
                });
                self.scroll_list(components, layout, 0.0, Some(point));
                return true;
            }
        }
        let list = list.filter(|list| inside(list.frame, point));
        let item = list.and_then(|list| {
            let mut items = list.items.into_iter();
            items.find(|(_, rect)| inside(*rect, point))
        });
        self.open_dropdown = None;
        match item {
            Some((index, _)) => {
                self.set_dropdown(components, node, index as u32);
                true
            }
            None => layout
                .rects
                .get(&node)
                .and_then(|rect| rect.screen_bounds())
                .is_none_or(|bounds| !inside(bounds, point)),
        }
    }

    /// Settings with the runtime values applied: fills, handles and
    /// scrolled content placed, toggles' check marks shown or hidden.
    pub fn drive(&self, components: &UiComponents) -> UiComponents {
        let mut driven = components.clone();
        let all = LiveControls {
            sliders: components.sliders.keys().copied().collect(),
            scrollbars: components.scrollbars.keys().copied().collect(),
            scroll_rects: components.scroll_rects.keys().copied().collect(),
            toggles: Vec::new(),
        };
        driven.rect_transforms.extend(self.places(components, &all));
        driven
    }

    /// The rectangles that controls place: fills, handles and scrolled
    /// content.
    pub(crate) fn places(
        &self,
        components: &UiComponents,
        controls: &LiveControls,
    ) -> BTreeMap<u32, RectTransformSettings> {
        type Places = BTreeMap<u32, RectTransformSettings>;
        let mut driven = Places::new();
        let own = |node: u32| {
            let rect = components.rect_transforms.get(&node);
            rect.copied().unwrap_or_default()
        };
        let set_anchors = |driven: &mut Places, node: u32, min: [f32; 2], max: [f32; 2]| {
            let rect = driven.entry(node).or_insert_with(|| own(node));
            rect.anchor_min = min;
            rect.anchor_max = max;
            rect.anchored_position = [0.0, 0.0];
            rect.size_delta = [0.0, 0.0];
            if min != max {
                return;
            }
            // A handle keeps its width (or height) across the bar.
            rect.size_delta = [20.0, 20.0];
        };
        for node in &controls.sliders {
            let Some(slider) = components.sliders.get(node) else {
                continue;
            };
            let value = self.sliders.get(node).copied().unwrap_or(slider.value);
            let t = slider.normalized(value);
            let (vertical, reversed) = (slider.direction.vertical(), slider.direction.reversed());
            let axis = |start: f32, end: f32| -> ([f32; 2], [f32; 2]) {
                if vertical {
                    ([0.0, start], [1.0, end])
                } else {
                    ([start, 0.0], [end, 1.0])
                }
            };
            if let Some(fill) = slider.fill_rect {
                let (min, max) = if reversed {
                    axis(1.0 - t, 1.0)
                } else {
                    axis(0.0, t)
                };
                set_anchors(&mut driven, fill, min, max);
            }
            if let Some(handle) = slider.handle_rect {
                let at = if reversed { 1.0 - t } else { t };
                let (min, max) = axis(at, at);
                let rect = driven.entry(handle).or_insert_with(|| own(handle));
                let size = rect.size_delta;
                rect.anchor_min = min;
                rect.anchor_max = max;
                rect.anchored_position = [0.0, 0.0];
                // Across the bar the handle stretches; along it, its width.
                rect.size_delta = if vertical {
                    [0.0, size[1].max(10.0)]
                } else {
                    [size[0].max(10.0), 0.0]
                };
                if vertical {
                    rect.anchor_min[0] = 0.0;
                    rect.anchor_max[0] = 1.0;
                } else {
                    rect.anchor_min[1] = 0.0;
                    rect.anchor_max[1] = 1.0;
                }
            }
        }
        for node in &controls.scrollbars {
            let Some(bar) = components.scrollbars.get(node) else {
                continue;
            };
            let Some(handle) = bar.handle_rect else {
                continue;
            };
            let value = self.scrollbars.get(node).copied().unwrap_or(bar.value);
            let size = self.bar_size(*node, bar);
            let mut start = value * (1.0 - size);
            if bar.direction.reversed() {
                start = 1.0 - size - start;
            }
            let (min, max) = if bar.direction.vertical() {
                ([0.0, start], [1.0, start + size])
            } else {
                ([start, 0.0], [start + size, 1.0])
            };
            set_anchors(&mut driven, handle, min, max);
        }
        for node in &controls.scroll_rects {
            let content = components.scroll_rects.get(node);
            let content = content.and_then(|scroll| scroll.content);
            let (Some(content), Some(offset)) = (content, self.scrolls.get(node)) else {
                continue;
            };
            let rect = driven.entry(content).or_insert_with(|| own(content));
            rect.anchored_position[0] += offset[0];
            rect.anchored_position[1] += offset[1];
        }
        driven
    }

    /// The text a Text object shows now: a script's, an Input Field's
    /// (masked for passwords), a Dropdown caption's, or its own.
    pub fn text_of(&self, components: &UiComponents, node: u32) -> Option<String> {
        for (&field_node, field) in &components.input_fields {
            if ![field.text_component, field.placeholder].contains(&Some(node)) {
                continue;
            }
            let typed = self
                .inputs
                .get(&field_node)
                .cloned()
                .unwrap_or_else(|| field.text.clone());
            if field.text_component == Some(node) {
                return Some(if field.content_type.hidden() {
                    "*".repeat(typed.chars().count())
                } else {
                    typed
                });
            }
            if field.placeholder == Some(node) && !typed.is_empty() {
                return Some(String::new());
            }
        }
        for (&dropdown_node, dropdown) in &components.dropdowns {
            if dropdown.caption_text == Some(node) {
                let value = self
                    .dropdowns
                    .get(&dropdown_node)
                    .copied()
                    .unwrap_or(dropdown.value);
                return Some(
                    dropdown
                        .options
                        .get(value as usize)
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        if let Some(text) = self.texts.get(&node) {
            return Some(text.clone());
        }
        components.texts.get(&node).map(|text| text.text.clone())
    }

    /// The same for many: those of fields and dropdowns are looked up once.
    #[cfg(feature = "render")]
    pub(crate) fn said<'a>(&'a self, components: &'a UiComponents) -> Said<'a> {
        let fields = components.input_fields.values();
        let fields = fields.flat_map(|own| [own.text_component, own.placeholder]);
        let lists = components.dropdowns.values().map(|own| own.caption_text);
        let special = fields.chain(lists).flatten();
        Said {
            special: special
                .filter_map(|node| Some((node, self.text_of(components, node)?)))
                .collect(),
            widgets: self,
            components,
        }
    }

    /// Objects hidden now: check marks of toggles that are off.
    pub fn hidden(&self, components: &UiComponents) -> BTreeSet<u32> {
        let all: Vec<u32> = components.toggles.keys().copied().collect();
        self.hidden_of(components, &all)
    }

    pub(crate) fn hidden_of(&self, components: &UiComponents, toggles: &[u32]) -> BTreeSet<u32> {
        let toggles = toggles.iter();
        toggles
            .filter_map(|id| Some((id, components.toggles.get(id)?)))
            .filter(|(id, toggle)| !self.toggles.get(id).copied().unwrap_or(toggle.is_on))
            .filter_map(|(_, toggle)| toggle.graphic)
            .collect()
    }

    /// Lay the UI out with the controls applied: fills, handles and
    /// scrolled content placed, check marks of toggles that are off hidden.
    pub fn layout(
        &self,
        components: &UiComponents,
        nodes: Vec<crate::ui::UiNode>,
        screen: [f32; 2],
    ) -> crate::ui::UiLayout {
        let mut state = crate::ui_state::UiState::default();
        state.take(components, nodes);
        let mut layout = UiLayout::default();
        state.lay_out(&components.clone().into(), self, screen, &mut layout);
        layout
    }

    /// A control's value for scripts (`ctx.value`).
    pub fn value(&self, components: &UiComponents, node: u32) -> Option<WidgetValue> {
        if let Some(toggle) = components.toggles.get(&node) {
            return Some(WidgetValue::Flag(
                self.toggles.get(&node).copied().unwrap_or(toggle.is_on),
            ));
        }
        if let Some(slider) = components.sliders.get(&node) {
            return Some(WidgetValue::Number(
                self.sliders.get(&node).copied().unwrap_or(slider.value),
            ));
        }
        if let Some(bar) = components.scrollbars.get(&node) {
            return Some(WidgetValue::Number(
                self.scrollbars.get(&node).copied().unwrap_or(bar.value),
            ));
        }
        if let Some(dropdown) = components.dropdowns.get(&node) {
            let value = self.dropdowns.get(&node).copied().unwrap_or(dropdown.value);
            return Some(WidgetValue::Number(value as f32));
        }
        if let Some(field) = components.input_fields.get(&node) {
            let text = self
                .inputs
                .get(&node)
                .cloned()
                .unwrap_or_else(|| field.text.clone());
            return Some(WidgetValue::Text(text));
        }
        None
    }

    /// A script's `ctx.value` written back.
    pub fn set_value(&mut self, components: &UiComponents, node: u32, value: &WidgetValue) {
        match value {
            WidgetValue::Flag(on) => {
                self.set_toggle(components, node, *on);
            }
            WidgetValue::Number(number) => {
                if components.sliders.contains_key(&node) {
                    self.set_slider(components, node, *number);
                } else if components.scrollbars.contains_key(&node) {
                    self.set_scrollbar(components, node, *number);
                } else if components.dropdowns.contains_key(&node) && *number >= 0.0 {
                    self.set_dropdown(components, node, number.round() as u32);
                }
            }
            WidgetValue::Text(text) => {
                if components.input_fields.contains_key(&node) {
                    self.set_input(components, node, text);
                }
            }
            WidgetValue::None => {}
        }
    }
}

/// What the texts of an interface say.
#[cfg(feature = "render")]
pub(crate) struct Said<'a> {
    special: BTreeMap<u32, String>,
    widgets: &'a WidgetRuntime,
    components: &'a UiComponents,
}

#[cfg(feature = "render")]
impl Said<'_> {
    /// Whether a text belongs to a field or a dropdown.
    pub fn special(&self) -> impl Iterator<Item = u32> + '_ {
        self.special.keys().copied()
    }

    pub fn get(&self, node: u32) -> Option<&str> {
        let special = self.special.get(&node);
        let own = || self.components.texts.get(&node).map(|text| &text.text);
        let text = special
            .or_else(|| self.widgets.texts.get(&node))
            .or_else(own)?;
        Some(text)
    }
}

fn inside(rect: [f32; 4], point: [f32; 2]) -> bool {
    point[0] >= rect[0]
        && point[1] >= rect[1]
        && point[0] < rect[0] + rect[2]
        && point[1] < rect[1] + rect[3]
}

/// An open dropdown's list under its rectangle (screen pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct DropdownList {
    pub node: u32,
    pub frame: [f32; 4],
    /// The options in sight: which one and where. Those at the edges may
    /// reach beyond the frame.
    pub items: Vec<(usize, [f32; 4])>,
    /// When there are more than fit.
    pub bar: Option<ListBar>,
    /// Options that fit, and how far the list goes on, in options.
    pub shown: f32,
    pub room: f32,
    pub scale: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListBar {
    pub track: [f32; 4],
    pub handle: [f32; 4],
}

/// The list of a dropdown with `scroll` options above its upper edge: below
/// it, or above where there is more room.
pub fn dropdown_list(
    components: &UiComponents,
    layout: &UiLayout,
    node: u32,
    scroll: f32,
) -> Option<DropdownList> {
    let dropdown = components.dropdowns.get(&node)?;
    let rect = layout.rects.get(&node)?;
    let [x, y, w, h] = rect.screen_bounds()?;
    let scale = layout
        .canvases
        .iter()
        .find(|canvas| canvas.node == rect.canvas)
        .map_or(1.0, |canvas| canvas.scale);
    let item = h.max(20.0 * scale);
    let count = dropdown.options.len();
    let whole = item * count as f32;
    let (below, above) = (layout.screen[1] - y - h, y);
    let down = whole <= below || (whole > above && below >= above);
    // At least one, however little room there is.
    let height = whole.min(if down { below } else { above }.max(item));
    let top = if down { y + h } else { y - height };
    let shown = height / item;
    let room = (count as f32 - shown).max(0.0);
    let scroll = scroll.clamp(0.0, room);
    let frame = [x, top, w, height];
    let bar = (room > 0.001).then(|| {
        let wide = (12.0 * scale).min(w * 0.5);
        let track = [x + w - wide, top, wide, height];
        let long = (height * shown / count as f32).max((20.0 * scale).min(height * 0.5));
        let at = top + (height - long) * scroll / room;
        ListBar {
            track,
            handle: [track[0], at, wide, long],
        }
    });
    let wide = bar.map_or(w, |bar| w - bar.track[2]);
    let first = scroll.floor() as usize;
    let items = (first..count)
        .map(|index| (index, top + item * (index as f32 - scroll)))
        .take_while(|(_, at)| *at < top + height - 0.01)
        .map(|(index, at)| (index, [x, at, wide, item]))
        .collect();
    Some(DropdownList {
        node,
        frame,
        items,
        bar,
        shown,
        room,
        scale,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{layout, UiNode};
    use serde_json::json;

    fn components() -> UiComponents {
        let mut ui = UiComponents::default();
        ui.canvases.insert(1, Default::default());
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            serde_json::from_value(json!({"anchor_min": [0.0, 0.0], "anchor_max": [0.0, 0.0], "pivot": [0.0, 0.0], "anchored_position": [x, y], "size_delta": [w, h]})).unwrap()
        };
        // A slider 200 × 20 at (100, 100) with fill (3) and handle (4).
        ui.rect_transforms
            .insert(2, rect(100.0, 100.0, 200.0, 20.0));
        ui.sliders.insert(
            2,
            SliderSettings {
                fill_rect: Some(3),
                handle_rect: Some(4),
                min_value: 0.0,
                max_value: 10.0,
                whole_numbers: true,
                on_value_changed: vec![UiCall {
                    target: Some(9),
                    function: "on_volume".into(),
                }],
                ..Default::default()
            },
        );
        // Two toggles of a group (7); 5 is on.
        for (id, on) in [(5, true), (6, false)] {
            ui.rect_transforms
                .insert(id, rect(0.0, 300.0 + id as f32 * 30.0, 30.0, 30.0));
            ui.toggles.insert(
                id,
                ToggleSettings {
                    is_on: on,
                    graphic: Some(id + 10),
                    group: Some(7),
                    ..Default::default()
                },
            );
        }
        ui.toggle_groups.insert(7, ToggleGroupSettings::default());
        ui.buttons.insert(
            8,
            ButtonSettings {
                on_click: vec![UiCall {
                    target: None,
                    function: "on_go".into(),
                }],
                ..Default::default()
            },
        );
        ui.texts.insert(20, TextSettings::default());
        ui.input_fields.insert(
            21,
            InputFieldSettings {
                text_component: Some(20),
                content_type: ContentType::IntegerNumber,
                character_limit: 4,
                ..Default::default()
            },
        );
        ui
    }

    fn nodes(ids: &[(u32, Option<u32>)]) -> Vec<UiNode> {
        ids.iter()
            .map(|&(node, parent)| UiNode {
                node,
                parent,
                alive: true,
            })
            .collect()
    }

    fn event(kind: EventKind, position: [f32; 2]) -> EventData {
        EventData {
            kind,
            button: 0,
            position,
            delta: [0.0; 2],
            scroll: 0.0,
            point: None,
            distance: 0.0,
            other: None,
            direction: [0; 2],
        }
    }

    #[test]
    fn sliders_follow_the_pointer_and_drive_their_fill_and_handle() {
        let ui = components();
        let objects = nodes(&[(1, None), (2, Some(1)), (3, Some(2)), (4, Some(2))]);
        let screen = [800.0, 600.0];
        let base = layout(&ui, &objects, screen);
        let mut runtime = WidgetRuntime::new(&ui);
        // 70 % along the bar: whole numbers round 7.
        let bar = base.rects[&2].screen_bounds().unwrap();
        let point = [bar[0] + bar[2] * 0.7, bar[1] + 5.0];
        runtime.event(&ui, &base, 2, &event(EventKind::PointerDown, point));
        assert_eq!(runtime.sliders[&2], 7.0);
        let calls = runtime.take_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            (calls[0].node, calls[0].function.as_str()),
            (9, "on_volume")
        );
        assert_eq!(calls[0].value, WidgetValue::Number(7.0));
        let driven = layout(&runtime.drive(&ui), &objects, screen);
        let fill = driven.rects[&3].screen_bounds().unwrap();
        assert!((fill[2] - 140.0).abs() < 1e-3, "{fill:?}");
        let handle = driven.rects[&4].screen_bounds().unwrap();
        assert!((handle[0] + handle[2] / 2.0 - (bar[0] + 140.0)).abs() < 1e-3);
        // Scripts set values too (clamped).
        runtime.set_value(&ui, 2, &WidgetValue::Number(99.0));
        assert_eq!(runtime.value(&ui, 2), Some(WidgetValue::Number(10.0)));
    }

    #[test]
    fn toggle_groups_buttons_and_input_fields() {
        let ui = components();
        let objects = nodes(&[
            (1, None),
            (5, Some(1)),
            (6, Some(1)),
            (8, Some(1)),
            (21, Some(1)),
        ]);
        let base = layout(&ui, &objects, [800.0, 600.0]);
        let mut runtime = WidgetRuntime::new(&ui);
        assert_eq!(runtime.hidden(&ui), [16].into());
        // Turning 6 on turns 5 off; 5 cannot be switched off directly.
        runtime.event(&ui, &base, 6, &event(EventKind::PointerClick, [0.0; 2]));
        assert_eq!((runtime.toggles[&5], runtime.toggles[&6]), (false, true));
        runtime.event(&ui, &base, 6, &event(EventKind::PointerClick, [0.0; 2]));
        assert!(runtime.toggles[&6], "a group keeps one on");
        assert_eq!(runtime.hidden(&ui), [15].into());
        runtime.event(&ui, &base, 8, &event(EventKind::PointerClick, [0.0; 2]));
        let calls = runtime.take_calls();
        assert_eq!(calls.last().unwrap().function, "on_go");
        assert_eq!(calls.last().unwrap().node, 8);
        // Input: digits only, at most four.
        runtime.event(&ui, &base, 21, &event(EventKind::PointerClick, [0.0; 2]));
        runtime.type_text(&ui, "12a345", 0, false);
        assert_eq!(runtime.inputs[&21], "1234");
        assert_eq!(runtime.text_of(&ui, 20).as_deref(), Some("1234"));
        runtime.type_text(&ui, "", 1, true);
        assert_eq!(runtime.inputs[&21], "123");
        assert_eq!(runtime.focused, None);
        assert_eq!(runtime.text_of(&ui, 20).as_deref(), Some("123"));
        // Hover and press tint the button.
        runtime.event(&ui, &base, 8, &event(EventKind::PointerEnter, [0.0; 2]));
        assert_eq!(runtime.state(&ui, 8, true), WidgetState::Highlighted);
        runtime.event(&ui, &base, 8, &event(EventKind::PointerDown, [0.0; 2]));
        assert_eq!(runtime.tint(&ui, &base, 8), ColorBlock::default().pressed);
        assert_eq!(runtime.state(&ui, 8, false), WidgetState::Disabled);
        runtime.reset(&ui);
        assert!(runtime.toggles[&5]);
    }

    #[test]
    fn dropdowns_open_pick_and_scroll_rects_clamp() {
        let mut ui = components();
        let rect = |x: f32, y: f32, w: f32, h: f32| {
            serde_json::from_value(json!({"anchor_min": [0.0, 0.0], "anchor_max": [0.0, 0.0], "pivot": [0.0, 0.0], "anchored_position": [x, y], "size_delta": [w, h]})).unwrap()
        };
        ui.rect_transforms
            .insert(30, rect(400.0, 400.0, 160.0, 30.0));
        ui.dropdowns.insert(30, DropdownSettings::default());
        ui.texts.insert(31, TextSettings::default());
        ui.dropdowns.get_mut(&30).unwrap().caption_text = Some(31);
        ui.rect_transforms.insert(40, rect(0.0, 0.0, 100.0, 100.0));
        ui.rect_transforms
            .insert(41, rect(0.0, -200.0, 100.0, 300.0));
        ui.scroll_rects.insert(
            40,
            ScrollRectSettings {
                content: Some(41),
                horizontal: false,
                movement_type: MovementType::Clamped,
                ..Default::default()
            },
        );
        let objects = nodes(&[(1, None), (30, Some(1)), (40, Some(1)), (41, Some(40))]);
        let base = layout(&ui, &objects, [800.0, 600.0]);
        let mut runtime = WidgetRuntime::new(&ui);
        runtime.event(&ui, &base, 30, &event(EventKind::PointerClick, [0.0; 2]));
        assert_eq!(runtime.open_dropdown, Some(30));
        let list = dropdown_list(&ui, &base, 30, 0.0).unwrap();
        assert_eq!(list.items.len(), 3);
        assert!(list.bar.is_none());
        let third = list.items[2].1;
        assert!(runtime.dropdown_click(&ui, &base, [third[0] + 2.0, third[1] + 2.0]));
        assert_eq!(runtime.dropdowns[&30], 2);
        assert_eq!(runtime.text_of(&ui, 31).as_deref(), Some("Option C"));
        assert_eq!(runtime.open_dropdown, None);
        // Scrolling: at most the 200 units the content overhangs.
        let mut wheel = event(EventKind::Scroll, [0.0; 2]);
        wheel.scroll = -100.0;
        runtime.event(&ui, &base, 40, &wheel);
        assert_eq!(runtime.scrolls[&40], [0.0, 200.0]);
        let driven = runtime.drive(&ui);
        assert_eq!(driven.rect_transforms[&41].anchored_position, [0.0, 0.0]);
    }

    #[test]
    fn a_list_and_its_bar_go_together() {
        let mut ui = components();
        let rect = |x: f32, w: f32, h: f32| {
            serde_json::from_value(json!({"anchor_min": [0.0, 1.0], "anchor_max": [0.0, 1.0], "pivot": [0.0, 1.0], "anchored_position": [x, 0.0], "size_delta": [w, h]})).unwrap()
        };
        ui.rect_transforms.insert(40, rect(0.0, 100.0, 100.0));
        ui.rect_transforms.insert(41, rect(0.0, 100.0, 400.0));
        ui.rect_transforms.insert(42, rect(100.0, 20.0, 100.0));
        ui.scrollbars.insert(
            42,
            ScrollbarSettings {
                direction: Direction::BottomToTop,
                handle_rect: Some(43),
                ..Default::default()
            },
        );
        ui.scroll_rects.insert(
            40,
            ScrollRectSettings {
                content: Some(41),
                vertical_scrollbar: Some(42),
                ..Default::default()
            },
        );
        let one = Some(1);
        let list = [
            (1, None),
            (40, one),
            (41, Some(40)),
            (42, one),
            (43, Some(42)),
        ];
        let base = layout(&ui, &nodes(&list), [800.0, 600.0]);
        let mut runtime = WidgetRuntime::new(&ui);
        runtime.tick(&ui, &base, 0.02);
        // The top, and a quarter of it is seen.
        assert_eq!(runtime.scrollbars[&42], 1.0);
        assert_eq!(
            runtime.drive(&ui).rect_transforms[&43].anchor_min,
            [0.0, 0.75]
        );
        // The wheel takes the bar along.
        let mut wheel = event(EventKind::Scroll, [0.0; 2]);
        wheel.scroll = -7.5;
        runtime.event(&ui, &base, 40, &wheel);
        runtime.tick(&ui, &base, 0.02);
        assert_eq!(
            (runtime.scrolls[&40], runtime.scrollbars[&42]),
            ([0.0, 150.0], 0.5)
        );
        // And the bar the list.
        runtime.event(
            &ui,
            &base,
            42,
            &event(EventKind::PointerDown, [110.0, 99.0]),
        );
        runtime.tick(&ui, &base, 0.02);
        assert_eq!(runtime.scrolls[&40], [0.0, 300.0]);
        runtime.tick(&ui, &base, 0.02);
        assert_eq!(
            (runtime.scrolls[&40], runtime.scrollbars[&42]),
            ([0.0, 300.0], 0.0)
        );
    }

    /// Thirty options in a view that has room for some of them.
    #[test]
    fn long_lists_scroll_to_every_option() {
        let mut ui = components();
        let place = json!({"anchor_min": [0.0, 1.0], "anchor_max": [0.0, 1.0], "pivot": [0.0, 1.0], "anchored_position": [100.0, -100.0], "size_delta": [160.0, 30.0]});
        ui.rect_transforms
            .insert(30, serde_json::from_value(place).unwrap());
        ui.dropdowns.insert(
            30,
            DropdownSettings {
                options: (0..30).map(|at| at.to_string()).collect(),
                value: 20,
                ..Default::default()
            },
        );
        let base = layout(&ui, &nodes(&[(1, None), (30, Some(1))]), [800.0, 445.0]);
        let mut runtime = WidgetRuntime::new(&ui);
        let click = event(EventKind::PointerClick, [110.0, 110.0]);
        runtime.event(&ui, &base, 30, &click);
        // 315 pixels below, ten options and a half, the chosen one in the
        // middle.
        let list = runtime.dropdown_list(&ui, &base).unwrap();
        assert_eq!(list.frame, [100.0, 130.0, 160.0, 315.0]);
        assert!(list.items.iter().any(|(index, _)| *index == 20));
        assert!((11..=12).contains(&list.items.len()));
        // The wheel goes to both ends and no further.
        runtime.scroll_list(&ui, &base, 100.0, None);
        let first = runtime.dropdown_list(&ui, &base).unwrap().items[0];
        assert_eq!(first, (0, [100.0, 130.0, 148.0, 30.0]));
        runtime.scroll_list(&ui, &base, -100.0, None);
        let list = runtime.dropdown_list(&ui, &base).unwrap();
        let (last, rect) = *list.items.last().unwrap();
        assert_eq!((last, rect[1] + rect[3]), (29, 445.0));
        // The bar, held by its handle and beside it.
        let bar = list.bar.unwrap();
        let grab = [bar.handle[0] + 2.0, bar.handle[1] + 5.0];
        assert!(runtime.dropdown_click(&ui, &base, grab));
        assert_eq!(runtime.open_dropdown, Some(30));
        assert_eq!(runtime.list_scroll, list.room, "it stays where it is");
        runtime.scroll_list(&ui, &base, 0.0, Some([0.0, 135.0]));
        assert_eq!(runtime.list_scroll, 0.0);
        runtime.scroll_list(&ui, &base, 0.0, None);
        assert!(runtime.dropdown_click(&ui, &base, [grab[0], 287.5]));
        assert!((runtime.list_scroll - list.room * 0.5).abs() < 0.01);
        // The release of that click is not one on the dropdown.
        runtime.event(&ui, &base, 30, &event(EventKind::PointerClick, grab));
        assert_eq!(runtime.open_dropdown, Some(30));
        // Arrows take the list along.
        for (up, wanted) in [(-1, 29), (1, 0)] {
            for _ in 0..40 {
                runtime.nudge(&ui, &base, 30, [0, up]);
            }
            let list = runtime.dropdown_list(&ui, &base).unwrap();
            assert_eq!(runtime.dropdowns[&30], wanted);
            let (_, rect) = *list
                .items
                .iter()
                .find(|(i, _)| *i == wanted as usize)
                .unwrap();
            assert!(rect[1] >= 129.9 && rect[1] + rect[3] <= 445.1, "{rect:?}");
        }
        assert!(runtime.dropdown_click(&ui, &base, [110.0, 200.0]));
        assert_eq!((runtime.open_dropdown, runtime.dropdowns[&30]), (None, 2));
    }

    #[test]
    fn elastic_scroll_rects_stretch_spring_back_and_coast() {
        let mut ui = components();
        let rect = |y: f32, h: f32| {
            serde_json::from_value(json!({"anchor_min": [0.0, 0.0], "anchor_max": [0.0, 0.0], "pivot": [0.0, 0.0], "anchored_position": [0.0, y], "size_delta": [100.0, h]})).unwrap()
        };
        ui.rect_transforms.insert(40, rect(0.0, 100.0));
        ui.rect_transforms.insert(41, rect(-200.0, 300.0));
        ui.scroll_rects.insert(
            40,
            ScrollRectSettings {
                content: Some(41),
                horizontal: false,
                ..Default::default()
            },
        );
        let objects = nodes(&[(1, None), (40, Some(1)), (41, Some(40))]);
        let base = layout(&ui, &objects, [800.0, 600.0]);
        let mut runtime = WidgetRuntime::new(&ui);
        let drag = |runtime: &mut WidgetRuntime, ui: &UiComponents, kind: EventKind, dy: f32| {
            let mut data = event(kind, [50.0, 550.0]);
            data.delta = [0.0, dy];
            runtime.event(ui, &base, 40, &data);
        };
        // Dragged down past the top: the content stretches less than the
        // pointer moved, then springs back once released.
        drag(&mut runtime, &ui, EventKind::BeginDrag, 0.0);
        drag(&mut runtime, &ui, EventKind::Drag, 80.0);
        let stretched = runtime.scrolls[&40][1];
        assert!(stretched < 0.0 && stretched > -80.0, "{stretched}");
        drag(&mut runtime, &ui, EventKind::Drag, 40.0);
        assert!(runtime.scrolls[&40][1] < stretched, "keeps stretching");
        runtime.tick(&ui, &base, 1.0 / 60.0);
        assert!(runtime.scrolls[&40][1] < 0.0, "held while dragged");
        drag(&mut runtime, &ui, EventKind::EndDrag, 0.0);
        for _ in 0..60 {
            runtime.tick(&ui, &base, 1.0 / 60.0);
        }
        assert_eq!(runtime.scrolls[&40][1], 0.0, "sprung back");
        // A fast upward drag keeps the content moving after release, slower
        // and slower, and it stops at the end.
        drag(&mut runtime, &ui, EventKind::BeginDrag, 0.0);
        drag(&mut runtime, &ui, EventKind::Drag, -10.0);
        drag(&mut runtime, &ui, EventKind::Drag, -10.0);
        drag(&mut runtime, &ui, EventKind::EndDrag, 0.0);
        let released = runtime.scrolls[&40][1];
        runtime.tick(&ui, &base, 1.0 / 60.0);
        let first = runtime.scrolls[&40][1] - released;
        runtime.tick(&ui, &base, 1.0 / 60.0);
        let second = runtime.scrolls[&40][1] - released - first;
        assert!(
            first > 0.0 && second > 0.0 && second < first,
            "{first} {second}"
        );
        for _ in 0..600 {
            runtime.tick(&ui, &base, 1.0 / 60.0);
        }
        let end = runtime.scrolls[&40][1];
        assert!(end <= 200.0 && end > released, "{end}");
        // Without inertia it stops where released.
        ui.scroll_rects.get_mut(&40).unwrap().inertia = false;
        runtime.scrolls.insert(40, [0.0, 50.0]);
        drag(&mut runtime, &ui, EventKind::BeginDrag, 0.0);
        drag(&mut runtime, &ui, EventKind::Drag, -10.0);
        drag(&mut runtime, &ui, EventKind::EndDrag, 0.0);
        let released = runtime.scrolls[&40][1];
        runtime.tick(&ui, &base, 1.0 / 60.0);
        assert_eq!(runtime.scrolls[&40][1], released);
    }
}
