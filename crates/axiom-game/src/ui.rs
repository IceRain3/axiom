//! Unity's UI layout for scene objects: **Canvas**, **Canvas Scaler**,
//! **Canvas Group**, **Rect Transform**, the **Horizontal / Vertical / Grid
//! Layout Groups**, **Layout Element**, **Content Size Fitter** and
//! **Aspect Ratio Fitter**. Every object under a Canvas is a UI object with
//! a Rect Transform (the default one when it has none); [`layout`] places
//! them for a screen size with Unity's rules. Settings are authored data;
//! the layout is plain arithmetic without JSON.
use axiom_core::{Error, Result};
use axiom_runtime::IdMap;
use glam::{Affine2, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// UI objects laid out per scene.
pub const MAX_UI_OBJECTS: usize = axiom_scene::MAX_NODES;

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

fn finite(values: &[f32]) -> bool {
    values
        .iter()
        .all(|value| value.is_finite() && value.abs() <= 1e6)
}

/// Position and size of a UI object relative to its parent's rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RectTransformSettings {
    /// Anchors: corners of the parent's rectangle (0..1) the object's
    /// corners follow. Equal anchors pin a point; apart, they stretch.
    pub anchor_min: [f32; 2],
    pub anchor_max: [f32; 2],
    /// The point (0..1 of its own size) positioned, rotated and scaled about.
    pub pivot: [f32; 2],
    /// Pivot offset from the anchors' reference point.
    pub anchored_position: [f32; 2],
    /// Size added to the anchors' span (the size itself with equal anchors).
    pub size_delta: [f32; 2],
    /// Rotation about the pivot, degrees.
    pub rotation: f32,
    pub scale: [f32; 2],
}

impl Default for RectTransformSettings {
    fn default() -> Self {
        Self {
            anchor_min: [0.5; 2],
            anchor_max: [0.5; 2],
            pivot: [0.5; 2],
            anchored_position: [0.0; 2],
            size_delta: [100.0; 2],
            rotation: 0.0,
            scale: [1.0; 2],
        }
    }
}

impl RectTransformSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            finite(&self.anchor_min)
                && finite(&self.anchor_max)
                && finite(&self.pivot)
                && finite(&self.anchored_position)
                && finite(&self.size_delta)
                && finite(&self.scale)
                && self.rotation.is_finite()
                && (0..2).all(|axis| {
                    (0.0..=1.0).contains(&self.anchor_min[axis])
                        && (0.0..=1.0).contains(&self.anchor_max[axis])
                        && self.anchor_min[axis] <= self.anchor_max[axis]
                }),
            "rect transform",
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    /// Drawn over the screen.
    #[default]
    ScreenSpaceOverlay,
    /// Over the screen through the camera (laid out like the overlay).
    ScreenSpaceCamera,
    /// A rectangle in the scene: the canvas object's transform places it,
    /// one canvas unit is one unit of its local space.
    WorldSpace,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasSettings {
    pub render_mode: RenderMode,
    /// Canvases with a higher order are on top.
    pub sort_order: i32,
    /// Round rectangles to whole screen pixels.
    pub pixel_perfect: bool,
}

impl Default for CanvasSettings {
    fn default() -> Self {
        Self {
            render_mode: RenderMode::ScreenSpaceOverlay,
            sort_order: 0,
            pixel_perfect: false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleMode {
    #[default]
    ConstantPixelSize,
    ScaleWithScreenSize,
    ConstantPhysicalSize,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenMatch {
    #[default]
    MatchWidthOrHeight,
    Expand,
    Shrink,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicalUnit {
    Centimeters,
    Millimeters,
    Inches,
    #[default]
    Points,
    Picas,
}

/// How a screen-space canvas scales with the screen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasScalerSettings {
    pub mode: ScaleMode,
    /// Constant Pixel Size: canvas units per pixel.
    pub scale_factor: f32,
    /// Scale With Screen Size: the resolution designed for.
    pub reference_resolution: [f32; 2],
    pub screen_match: ScreenMatch,
    /// 0 matches the width, 1 the height.
    pub match_width_or_height: f32,
    /// Constant Physical Size: the unit and the screen DPI assumed.
    pub physical_unit: PhysicalUnit,
    pub fallback_dpi: f32,
}

impl Default for CanvasScalerSettings {
    fn default() -> Self {
        Self {
            mode: ScaleMode::ConstantPixelSize,
            scale_factor: 1.0,
            reference_resolution: [800.0, 600.0],
            screen_match: ScreenMatch::MatchWidthOrHeight,
            match_width_or_height: 0.0,
            physical_unit: PhysicalUnit::Points,
            fallback_dpi: 96.0,
        }
    }
}

impl CanvasScalerSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.01..=100.0).contains(&self.scale_factor)
                && self
                    .reference_resolution
                    .iter()
                    .all(|v| (1.0..=100_000.0).contains(v))
                && (0.0..=1.0).contains(&self.match_width_or_height)
                && (1.0..=2000.0).contains(&self.fallback_dpi),
            "canvas scaler",
        )
    }

    /// Canvas units → screen pixels for a screen of `size` pixels.
    pub fn factor(&self, size: [f32; 2]) -> f32 {
        let factor = match self.mode {
            ScaleMode::ConstantPixelSize => self.scale_factor,
            ScaleMode::ScaleWithScreenSize => {
                let [rw, rh] = self.reference_resolution;
                let (x, y) = (size[0] / rw, size[1] / rh);
                match self.screen_match {
                    ScreenMatch::MatchWidthOrHeight => {
                        let t = self.match_width_or_height;
                        2f32.powf(x.max(1e-6).log2() * (1.0 - t) + y.max(1e-6).log2() * t)
                    }
                    ScreenMatch::Expand => x.min(y),
                    ScreenMatch::Shrink => x.max(y),
                }
            }
            ScaleMode::ConstantPhysicalSize => {
                let per_inch = match self.physical_unit {
                    PhysicalUnit::Centimeters => 2.54,
                    PhysicalUnit::Millimeters => 25.4,
                    PhysicalUnit::Inches => 1.0,
                    PhysicalUnit::Points => 72.0,
                    PhysicalUnit::Picas => 6.0,
                };
                self.fallback_dpi / per_inch
            }
        };
        if factor.is_finite() && factor > 1e-4 {
            factor
        } else {
            1.0
        }
    }
}

/// Fades and switches off input for a whole branch.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CanvasGroupSettings {
    pub alpha: f32,
    pub interactable: bool,
    pub blocks_raycasts: bool,
    pub ignore_parent_groups: bool,
}

impl Default for CanvasGroupSettings {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            interactable: true,
            blocks_raycasts: true,
            ignore_parent_groups: false,
        }
    }
}

/// Where children sit in spare room (Unity's TextAnchor order).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alignment {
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

impl Alignment {
    /// 0, 0.5 or 1 along x (left → right) or y (top → bottom).
    fn along(self, axis: usize) -> f32 {
        let index = self as usize;
        if axis == 0 {
            (index % 3) as f32 * 0.5
        } else {
            (index / 3) as f32 * 0.5
        }
    }
}

/// Left, right, top, bottom.
pub type Padding = [f32; 4];

fn padding_ok(padding: &Padding) -> bool {
    padding
        .iter()
        .all(|value| (-10_000.0..=10_000.0).contains(value))
}

/// Horizontal or Vertical Layout Group.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayoutGroupSettings {
    pub padding: Padding,
    pub spacing: f32,
    pub child_alignment: Alignment,
    pub reverse_arrangement: bool,
    pub control_child_size: [bool; 2],
    pub use_child_scale: [bool; 2],
    pub child_force_expand: [bool; 2],
}

impl Default for LayoutGroupSettings {
    fn default() -> Self {
        Self {
            padding: [0.0; 4],
            spacing: 0.0,
            child_alignment: Alignment::UpperLeft,
            reverse_arrangement: false,
            control_child_size: [false; 2],
            use_child_scale: [false; 2],
            child_force_expand: [true; 2],
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corner {
    #[default]
    UpperLeft,
    UpperRight,
    LowerLeft,
    LowerRight,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Constraint {
    #[default]
    Flexible,
    FixedColumnCount,
    FixedRowCount,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GridLayoutSettings {
    pub padding: Padding,
    pub cell_size: [f32; 2],
    pub spacing: [f32; 2],
    pub start_corner: Corner,
    pub start_axis: Axis,
    pub child_alignment: Alignment,
    pub constraint: Constraint,
    pub constraint_count: u32,
}

impl Default for GridLayoutSettings {
    fn default() -> Self {
        Self {
            padding: [0.0; 4],
            cell_size: [100.0; 2],
            spacing: [0.0; 2],
            start_corner: Corner::UpperLeft,
            start_axis: Axis::Horizontal,
            child_alignment: Alignment::UpperLeft,
            constraint: Constraint::Flexible,
            constraint_count: 2,
        }
    }
}

/// Sizes a layout group gives this object (unset: the group decides).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayoutElementSettings {
    pub ignore_layout: bool,
    pub min_width: Option<f32>,
    pub min_height: Option<f32>,
    pub preferred_width: Option<f32>,
    pub preferred_height: Option<f32>,
    pub flexible_width: Option<f32>,
    pub flexible_height: Option<f32>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    #[default]
    Unconstrained,
    MinSize,
    PreferredSize,
}

/// Sizes its object to its content (its layout group's sizes).
#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContentSizeFitterSettings {
    pub horizontal: FitMode,
    pub vertical: FitMode,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AspectMode {
    #[default]
    None,
    WidthControlsHeight,
    HeightControlsWidth,
    FitInParent,
    EnvelopeParent,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AspectRatioFitterSettings {
    pub mode: AspectMode,
    /// Width / height.
    pub ratio: f32,
}

impl Default for AspectRatioFitterSettings {
    fn default() -> Self {
        Self {
            mode: AspectMode::None,
            ratio: 1.0,
        }
    }
}

/// The kinds of layout component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UiComponentKind {
    AspectRatioFitter,
    Canvas,
    CanvasGroup,
    CanvasScaler,
    ContentSizeFitter,
    GridLayoutGroup,
    HorizontalLayoutGroup,
    LayoutElement,
    RectTransform,
    VerticalLayoutGroup,
    Image,
    RawImage,
    Text,
    Mask,
    RectMask2d,
    Outline,
    Shadow,
    PositionAsUv1,
    Selectable,
    Button,
    Toggle,
    ToggleGroup,
    Slider,
    Scrollbar,
    ScrollRect,
    Dropdown,
    InputField,
}

impl UiComponentKind {
    pub const ALL: [UiComponentKind; 27] = [
        UiComponentKind::AspectRatioFitter,
        UiComponentKind::Canvas,
        UiComponentKind::CanvasGroup,
        UiComponentKind::CanvasScaler,
        UiComponentKind::ContentSizeFitter,
        UiComponentKind::GridLayoutGroup,
        UiComponentKind::HorizontalLayoutGroup,
        UiComponentKind::LayoutElement,
        UiComponentKind::RectTransform,
        UiComponentKind::VerticalLayoutGroup,
        UiComponentKind::Image,
        UiComponentKind::RawImage,
        UiComponentKind::Text,
        UiComponentKind::Mask,
        UiComponentKind::RectMask2d,
        UiComponentKind::Outline,
        UiComponentKind::Shadow,
        UiComponentKind::PositionAsUv1,
        UiComponentKind::Selectable,
        UiComponentKind::Button,
        UiComponentKind::Toggle,
        UiComponentKind::ToggleGroup,
        UiComponentKind::Slider,
        UiComponentKind::Scrollbar,
        UiComponentKind::ScrollRect,
        UiComponentKind::Dropdown,
        UiComponentKind::InputField,
    ];

    pub fn name(self) -> &'static str {
        match self {
            UiComponentKind::AspectRatioFitter => "aspect_ratio_fitter",
            UiComponentKind::Canvas => "canvas",
            UiComponentKind::CanvasGroup => "canvas_group",
            UiComponentKind::CanvasScaler => "canvas_scaler",
            UiComponentKind::ContentSizeFitter => "content_size_fitter",
            UiComponentKind::GridLayoutGroup => "grid_layout_group",
            UiComponentKind::HorizontalLayoutGroup => "horizontal_layout_group",
            UiComponentKind::LayoutElement => "layout_element",
            UiComponentKind::RectTransform => "rect_transform",
            UiComponentKind::VerticalLayoutGroup => "vertical_layout_group",
            UiComponentKind::Image => "image",
            UiComponentKind::RawImage => "raw_image",
            UiComponentKind::Text => "text",
            UiComponentKind::Mask => "mask",
            UiComponentKind::RectMask2d => "rect_mask_2d",
            UiComponentKind::Outline => "outline",
            UiComponentKind::Shadow => "shadow",
            UiComponentKind::PositionAsUv1 => "position_as_uv1",
            UiComponentKind::Selectable => "selectable",
            UiComponentKind::Button => "button",
            UiComponentKind::Toggle => "toggle",
            UiComponentKind::ToggleGroup => "toggle_group",
            UiComponentKind::Slider => "slider",
            UiComponentKind::Scrollbar => "scrollbar",
            UiComponentKind::ScrollRect => "scroll_rect",
            UiComponentKind::Dropdown => "dropdown",
            UiComponentKind::InputField => "input_field",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            UiComponentKind::AspectRatioFitter => "Aspect Ratio Fitter",
            UiComponentKind::Canvas => "Canvas",
            UiComponentKind::CanvasGroup => "Canvas Group",
            UiComponentKind::CanvasScaler => "Canvas Scaler",
            UiComponentKind::ContentSizeFitter => "Content Size Fitter",
            UiComponentKind::GridLayoutGroup => "Grid Layout Group",
            UiComponentKind::HorizontalLayoutGroup => "Horizontal Layout Group",
            UiComponentKind::LayoutElement => "Layout Element",
            UiComponentKind::RectTransform => "Rect Transform",
            UiComponentKind::VerticalLayoutGroup => "Vertical Layout Group",
            UiComponentKind::Image => "Image",
            UiComponentKind::RawImage => "Raw Image",
            UiComponentKind::Text => "Text",
            UiComponentKind::Mask => "Mask",
            UiComponentKind::RectMask2d => "Rect Mask 2D",
            UiComponentKind::Outline => "Outline",
            UiComponentKind::Shadow => "Shadow",
            UiComponentKind::PositionAsUv1 => "Position As UV1",
            UiComponentKind::Selectable => "Selectable",
            UiComponentKind::Button => "Button",
            UiComponentKind::Toggle => "Toggle",
            UiComponentKind::ToggleGroup => "Toggle Group",
            UiComponentKind::Slider => "Slider",
            UiComponentKind::Scrollbar => "Scrollbar",
            UiComponentKind::ScrollRect => "Scroll Rect",
            UiComponentKind::Dropdown => "Dropdown",
            UiComponentKind::InputField => "Input Field",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Layout components by object id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rect_transforms: BTreeMap<u32, RectTransformSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub canvases: BTreeMap<u32, CanvasSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub canvas_scalers: BTreeMap<u32, CanvasScalerSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub canvas_groups: BTreeMap<u32, CanvasGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub horizontal_groups: BTreeMap<u32, LayoutGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub vertical_groups: BTreeMap<u32, LayoutGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub grid_groups: BTreeMap<u32, GridLayoutSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub layout_elements: BTreeMap<u32, LayoutElementSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub content_fitters: BTreeMap<u32, ContentSizeFitterSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub aspect_fitters: BTreeMap<u32, AspectRatioFitterSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<u32, crate::ui_widgets::ImageSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub raw_images: BTreeMap<u32, crate::ui_widgets::RawImageSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<u32, crate::ui_widgets::TextSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub masks: BTreeMap<u32, crate::ui_widgets::MaskSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rect_masks: BTreeMap<u32, crate::ui_widgets::RectMask2dSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub outlines: BTreeMap<u32, crate::ui_widgets::ShadowSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shadows: BTreeMap<u32, crate::ui_widgets::ShadowSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub position_as_uv1: BTreeMap<u32, crate::ui_widgets::PositionAsUv1Settings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub selectables: BTreeMap<u32, crate::ui_widgets::SelectableSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub buttons: BTreeMap<u32, crate::ui_widgets::ButtonSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub toggles: BTreeMap<u32, crate::ui_widgets::ToggleSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub toggle_groups: BTreeMap<u32, crate::ui_widgets::ToggleGroupSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sliders: BTreeMap<u32, crate::ui_widgets::SliderSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scrollbars: BTreeMap<u32, crate::ui_widgets::ScrollbarSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub scroll_rects: BTreeMap<u32, crate::ui_widgets::ScrollRectSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub dropdowns: BTreeMap<u32, crate::ui_widgets::DropdownSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub input_fields: BTreeMap<u32, crate::ui_widgets::InputFieldSettings>,
    /// Further Shadows (false) and Outlines (true) of objects that have
    /// several (set up for a game, never saved here).
    #[serde(skip)]
    pub more_shadows: Vec<(u32, bool, crate::ui_widgets::ShadowSettings)>,
}

macro_rules! ui_maps {
    ($self:ident, $map:ident => $body:expr) => {{
        {
            let $map = &mut $self.rect_transforms;
            $body
        }
        {
            let $map = &mut $self.canvases;
            $body
        }
        {
            let $map = &mut $self.canvas_scalers;
            $body
        }
        {
            let $map = &mut $self.canvas_groups;
            $body
        }
        {
            let $map = &mut $self.horizontal_groups;
            $body
        }
        {
            let $map = &mut $self.vertical_groups;
            $body
        }
        {
            let $map = &mut $self.grid_groups;
            $body
        }
        {
            let $map = &mut $self.layout_elements;
            $body
        }
        {
            let $map = &mut $self.content_fitters;
            $body
        }
        {
            let $map = &mut $self.aspect_fitters;
            $body
        }
        {
            let $map = &mut $self.images;
            $body
        }
        {
            let $map = &mut $self.raw_images;
            $body
        }
        {
            let $map = &mut $self.texts;
            $body
        }
        {
            let $map = &mut $self.masks;
            $body
        }
        {
            let $map = &mut $self.rect_masks;
            $body
        }
        {
            let $map = &mut $self.outlines;
            $body
        }
        {
            let $map = &mut $self.shadows;
            $body
        }
        {
            let $map = &mut $self.position_as_uv1;
            $body
        }
        {
            let $map = &mut $self.selectables;
            $body
        }
        {
            let $map = &mut $self.buttons;
            $body
        }
        {
            let $map = &mut $self.toggles;
            $body
        }
        {
            let $map = &mut $self.toggle_groups;
            $body
        }
        {
            let $map = &mut $self.sliders;
            $body
        }
        {
            let $map = &mut $self.scrollbars;
            $body
        }
        {
            let $map = &mut $self.scroll_rects;
            $body
        }
        {
            let $map = &mut $self.dropdowns;
            $body
        }
        {
            let $map = &mut $self.input_fields;
            $body
        }
    }};
}

impl UiComponents {
    /// Hand the Shadow or Outline of `from` to `to`, beside its own.
    pub fn repeat_shadow(&mut self, from: u32, to: u32, kind: UiComponentKind) {
        let outline = kind == UiComponentKind::Outline;
        let map = if outline {
            &mut self.outlines
        } else {
            &mut self.shadows
        };
        if let Some(settings) = map.remove(&from) {
            self.more_shadows.push((to, outline, settings));
        }
    }

    pub fn is_empty(&self) -> bool {
        let mut empty = true;
        let mut this = self.clone();
        ui_maps!(this, map => empty &= map.is_empty());
        empty
    }

    pub fn objects(&self) -> BTreeSet<u32> {
        let mut all = BTreeSet::new();
        for kind in UiComponentKind::ALL {
            all.extend(self.ids(kind));
        }
        all
    }

    fn ids(&self, kind: UiComponentKind) -> Vec<u32> {
        match kind {
            UiComponentKind::RectTransform => self.rect_transforms.keys().copied().collect(),
            UiComponentKind::Canvas => self.canvases.keys().copied().collect(),
            UiComponentKind::CanvasScaler => self.canvas_scalers.keys().copied().collect(),
            UiComponentKind::CanvasGroup => self.canvas_groups.keys().copied().collect(),
            UiComponentKind::HorizontalLayoutGroup => {
                self.horizontal_groups.keys().copied().collect()
            }
            UiComponentKind::VerticalLayoutGroup => self.vertical_groups.keys().copied().collect(),
            UiComponentKind::GridLayoutGroup => self.grid_groups.keys().copied().collect(),
            UiComponentKind::LayoutElement => self.layout_elements.keys().copied().collect(),
            UiComponentKind::ContentSizeFitter => self.content_fitters.keys().copied().collect(),
            UiComponentKind::AspectRatioFitter => self.aspect_fitters.keys().copied().collect(),
            UiComponentKind::Image => self.images.keys().copied().collect(),
            UiComponentKind::RawImage => self.raw_images.keys().copied().collect(),
            UiComponentKind::Text => self.texts.keys().copied().collect(),
            UiComponentKind::Mask => self.masks.keys().copied().collect(),
            UiComponentKind::RectMask2d => self.rect_masks.keys().copied().collect(),
            UiComponentKind::Outline => self.outlines.keys().copied().collect(),
            UiComponentKind::Shadow => self.shadows.keys().copied().collect(),
            UiComponentKind::PositionAsUv1 => self.position_as_uv1.keys().copied().collect(),
            UiComponentKind::Selectable => self.selectables.keys().copied().collect(),
            UiComponentKind::Button => self.buttons.keys().copied().collect(),
            UiComponentKind::Toggle => self.toggles.keys().copied().collect(),
            UiComponentKind::ToggleGroup => self.toggle_groups.keys().copied().collect(),
            UiComponentKind::Slider => self.sliders.keys().copied().collect(),
            UiComponentKind::Scrollbar => self.scrollbars.keys().copied().collect(),
            UiComponentKind::ScrollRect => self.scroll_rects.keys().copied().collect(),
            UiComponentKind::Dropdown => self.dropdowns.keys().copied().collect(),
            UiComponentKind::InputField => self.input_fields.keys().copied().collect(),
        }
    }

    pub fn has(&self, id: u32, kind: UiComponentKind) -> bool {
        match kind {
            UiComponentKind::RectTransform => self.rect_transforms.contains_key(&id),
            UiComponentKind::Canvas => self.canvases.contains_key(&id),
            UiComponentKind::CanvasScaler => self.canvas_scalers.contains_key(&id),
            UiComponentKind::CanvasGroup => self.canvas_groups.contains_key(&id),
            UiComponentKind::HorizontalLayoutGroup => self.horizontal_groups.contains_key(&id),
            UiComponentKind::VerticalLayoutGroup => self.vertical_groups.contains_key(&id),
            UiComponentKind::GridLayoutGroup => self.grid_groups.contains_key(&id),
            UiComponentKind::LayoutElement => self.layout_elements.contains_key(&id),
            UiComponentKind::ContentSizeFitter => self.content_fitters.contains_key(&id),
            UiComponentKind::AspectRatioFitter => self.aspect_fitters.contains_key(&id),
            UiComponentKind::Image => self.images.contains_key(&id),
            UiComponentKind::RawImage => self.raw_images.contains_key(&id),
            UiComponentKind::Text => self.texts.contains_key(&id),
            UiComponentKind::Mask => self.masks.contains_key(&id),
            UiComponentKind::RectMask2d => self.rect_masks.contains_key(&id),
            UiComponentKind::Outline => self.outlines.contains_key(&id),
            UiComponentKind::Shadow => self.shadows.contains_key(&id),
            UiComponentKind::PositionAsUv1 => self.position_as_uv1.contains_key(&id),
            UiComponentKind::Selectable => self.selectables.contains_key(&id),
            UiComponentKind::Button => self.buttons.contains_key(&id),
            UiComponentKind::Toggle => self.toggles.contains_key(&id),
            UiComponentKind::ToggleGroup => self.toggle_groups.contains_key(&id),
            UiComponentKind::Slider => self.sliders.contains_key(&id),
            UiComponentKind::Scrollbar => self.scrollbars.contains_key(&id),
            UiComponentKind::ScrollRect => self.scroll_rects.contains_key(&id),
            UiComponentKind::Dropdown => self.dropdowns.contains_key(&id),
            UiComponentKind::InputField => self.input_fields.contains_key(&id),
        }
    }

    pub fn kinds(&self, id: u32) -> Vec<UiComponentKind> {
        UiComponentKind::ALL
            .into_iter()
            .filter(|&kind| self.has(id, kind))
            .collect()
    }

    /// A component's settings as JSON (authoring commands only).
    pub fn get(&self, id: u32, kind: UiComponentKind) -> Option<Value> {
        fn json<T: Serialize>(value: Option<&T>) -> Option<Value> {
            value.and_then(|value| serde_json::to_value(value).ok())
        }
        match kind {
            UiComponentKind::RectTransform => json(self.rect_transforms.get(&id)),
            UiComponentKind::Canvas => json(self.canvases.get(&id)),
            UiComponentKind::CanvasScaler => json(self.canvas_scalers.get(&id)),
            UiComponentKind::CanvasGroup => json(self.canvas_groups.get(&id)),
            UiComponentKind::HorizontalLayoutGroup => json(self.horizontal_groups.get(&id)),
            UiComponentKind::VerticalLayoutGroup => json(self.vertical_groups.get(&id)),
            UiComponentKind::GridLayoutGroup => json(self.grid_groups.get(&id)),
            UiComponentKind::LayoutElement => json(self.layout_elements.get(&id)),
            UiComponentKind::ContentSizeFitter => json(self.content_fitters.get(&id)),
            UiComponentKind::AspectRatioFitter => json(self.aspect_fitters.get(&id)),
            UiComponentKind::Image => json(self.images.get(&id)),
            UiComponentKind::RawImage => json(self.raw_images.get(&id)),
            UiComponentKind::Text => json(self.texts.get(&id)),
            UiComponentKind::Mask => json(self.masks.get(&id)),
            UiComponentKind::RectMask2d => json(self.rect_masks.get(&id)),
            UiComponentKind::Outline => json(self.outlines.get(&id)),
            UiComponentKind::Shadow => json(self.shadows.get(&id)),
            UiComponentKind::PositionAsUv1 => json(self.position_as_uv1.get(&id)),
            UiComponentKind::Selectable => json(self.selectables.get(&id)),
            UiComponentKind::Button => json(self.buttons.get(&id)),
            UiComponentKind::Toggle => json(self.toggles.get(&id)),
            UiComponentKind::ToggleGroup => json(self.toggle_groups.get(&id)),
            UiComponentKind::Slider => json(self.sliders.get(&id)),
            UiComponentKind::Scrollbar => json(self.scrollbars.get(&id)),
            UiComponentKind::ScrollRect => json(self.scroll_rects.get(&id)),
            UiComponentKind::Dropdown => json(self.dropdowns.get(&id)),
            UiComponentKind::InputField => json(self.input_fields.get(&id)),
        }
    }

    /// Add or replace from JSON (`Some(None)`: the defaults) or remove
    /// (`None`). Rules across components are checked by [`Self::validate`].
    pub fn set(
        &mut self,
        id: u32,
        kind: UiComponentKind,
        settings: Option<Option<Value>>,
    ) -> Result<()> {
        fn parse<T: serde::de::DeserializeOwned + Default>(value: Option<Value>) -> Result<T> {
            match value {
                None => Ok(T::default()),
                Some(value) => {
                    serde_json::from_value(value).map_err(|error| Error(error.to_string()))
                }
            }
        }
        macro_rules! apply {
            ($map:ident) => {
                apply!($map, settings)
            };
            ($map:ident, $settings:expr) => {
                match $settings {
                    None => {
                        self.$map
                            .remove(&id)
                            .ok_or_else(|| Error(format!("the object has no {}", kind.title())))?;
                    }
                    Some(value) => {
                        self.$map.insert(id, parse(value)?);
                    }
                }
            };
        }
        match kind {
            UiComponentKind::RectTransform => apply!(rect_transforms),
            UiComponentKind::Canvas => apply!(canvases),
            UiComponentKind::CanvasScaler => apply!(canvas_scalers),
            UiComponentKind::CanvasGroup => apply!(canvas_groups),
            UiComponentKind::HorizontalLayoutGroup => apply!(horizontal_groups),
            UiComponentKind::VerticalLayoutGroup => apply!(vertical_groups),
            UiComponentKind::GridLayoutGroup => apply!(grid_groups),
            UiComponentKind::LayoutElement => apply!(layout_elements),
            UiComponentKind::ContentSizeFitter => apply!(content_fitters),
            UiComponentKind::AspectRatioFitter => apply!(aspect_fitters),
            UiComponentKind::Image => apply!(images),
            UiComponentKind::RawImage => apply!(raw_images),
            UiComponentKind::Text => {
                // Who says nothing makes a new one.
                let settings = settings.map(|value| {
                    value.map(|mut value| {
                        if let Some(map) = value.as_object_mut() {
                            map.entry("rich_text").or_insert(true.into());
                        }
                        value
                    })
                });
                apply!(texts, settings)
            }
            UiComponentKind::Mask => apply!(masks),
            UiComponentKind::RectMask2d => apply!(rect_masks),
            UiComponentKind::Outline => apply!(outlines),
            UiComponentKind::Shadow => apply!(shadows),
            UiComponentKind::PositionAsUv1 => apply!(position_as_uv1),
            UiComponentKind::Selectable => apply!(selectables),
            UiComponentKind::Button => apply!(buttons),
            UiComponentKind::Toggle => apply!(toggles),
            UiComponentKind::ToggleGroup => apply!(toggle_groups),
            UiComponentKind::Slider => apply!(sliders),
            UiComponentKind::Scrollbar => apply!(scrollbars),
            UiComponentKind::ScrollRect => apply!(scroll_rects),
            UiComponentKind::Dropdown => apply!(dropdowns),
            UiComponentKind::InputField => apply!(input_fields),
        }
        Ok(())
    }

    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        ui_maps!(self, map => map.retain(|id, _| keep(*id)));
    }

    pub fn copy_object(&mut self, from: &UiComponents, source: u32, to: u32) {
        macro_rules! copy {
            ($field:ident) => {
                if let Some(settings) = from.$field.get(&source) {
                    self.$field.insert(to, settings.clone());
                }
            };
        }
        copy!(rect_transforms);
        copy!(canvases);
        copy!(canvas_scalers);
        copy!(canvas_groups);
        copy!(horizontal_groups);
        copy!(vertical_groups);
        copy!(grid_groups);
        copy!(layout_elements);
        copy!(content_fitters);
        copy!(aspect_fitters);
        copy!(images);
        copy!(raw_images);
        copy!(texts);
        copy!(masks);
        copy!(rect_masks);
        copy!(outlines);
        copy!(shadows);
        copy!(position_as_uv1);
        copy!(selectables);
        copy!(buttons);
        copy!(toggles);
        copy!(toggle_groups);
        copy!(sliders);
        copy!(scrollbars);
        copy!(scroll_rects);
        copy!(dropdowns);
        copy!(input_fields);
    }

    /// Whether an object is something drawn that takes the pointer; None:
    /// it draws nothing.
    pub fn raycast_target(&self, id: u32) -> Option<bool> {
        let image = self.images.get(&id).map(|own| own.raycast_target);
        let raw = || self.raw_images.get(&id).map(|own| own.raycast_target);
        let text = || self.texts.get(&id).map(|own| own.raycast_target);
        image.or_else(raw).or_else(text)
    }

    /// Whether what is under this object is seen only inside of it.
    pub fn clips(&self, id: u32) -> bool {
        self.masks.contains_key(&id) || self.rect_masks.contains_key(&id)
    }

    /// The components of one object alone.
    pub(crate) fn only(&self, id: u32) -> UiComponents {
        let mut out = UiComponents::default();
        out.copy_object(self, id, id);
        out
    }

    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> UiComponents {
        macro_rules! rekey {
            ($field:ident) => {
                self.$field
                    .iter()
                    .filter_map(|(id, settings)| map(*id).map(|id| (id, settings.clone())))
                    .collect()
            };
        }
        let mut out = UiComponents {
            images: rekey!(images),
            raw_images: rekey!(raw_images),
            texts: rekey!(texts),
            masks: rekey!(masks),
            rect_masks: rekey!(rect_masks),
            outlines: rekey!(outlines),
            shadows: rekey!(shadows),
            position_as_uv1: rekey!(position_as_uv1),
            selectables: rekey!(selectables),
            buttons: rekey!(buttons),
            toggles: rekey!(toggles),
            toggle_groups: rekey!(toggle_groups),
            sliders: rekey!(sliders),
            scrollbars: rekey!(scrollbars),
            scroll_rects: rekey!(scroll_rects),
            dropdowns: rekey!(dropdowns),
            input_fields: rekey!(input_fields),
            rect_transforms: rekey!(rect_transforms),
            canvases: rekey!(canvases),
            canvas_scalers: rekey!(canvas_scalers),
            canvas_groups: rekey!(canvas_groups),
            horizontal_groups: rekey!(horizontal_groups),
            vertical_groups: rekey!(vertical_groups),
            grid_groups: rekey!(grid_groups),
            layout_elements: rekey!(layout_elements),
            content_fitters: rekey!(content_fitters),
            aspect_fitters: rekey!(aspect_fitters),
            more_shadows: Vec::new(),
        };
        crate::ui_widgets::remap_references(&mut out, &map);
        out
    }

    /// Unity's rules: a Canvas Scaler beside a Canvas, one layout group per
    /// object, settings in range, known objects.
    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        let all = self.objects();
        if all.is_empty() {
            return Ok(());
        }
        let objects = all.len();
        if objects > MAX_UI_OBJECTS {
            return Err(Error(format!(
                "a scene can have at most {MAX_UI_OBJECTS} UI objects, this one has {objects}"
            )));
        }
        if all.into_iter().any(|id| !known(id)) {
            return Err(Error("layout component on an unknown object".into()));
        }
        if self
            .canvas_scalers
            .keys()
            .any(|id| !self.canvases.contains_key(id))
        {
            return Err(Error("a Canvas Scaler needs a Canvas on its object".into()));
        }
        for id in self.objects() {
            let graphics = [
                self.images.contains_key(&id),
                self.raw_images.contains_key(&id),
                self.texts.contains_key(&id),
            ];
            if graphics.iter().filter(|on| **on).count() > 1 {
                return Err(Error(
                    "an object has one graphic (Image, Raw Image or Text)".into(),
                ));
            }
            let controls = [
                self.selectables.contains_key(&id),
                self.buttons.contains_key(&id),
                self.toggles.contains_key(&id),
                self.sliders.contains_key(&id),
                self.scrollbars.contains_key(&id),
                self.dropdowns.contains_key(&id),
                self.input_fields.contains_key(&id),
            ];
            if controls.iter().filter(|on| **on).count() > 1 {
                return Err(Error("an object has one control (Selectable kind)".into()));
            }
            let groups = [
                self.horizontal_groups.contains_key(&id),
                self.vertical_groups.contains_key(&id),
                self.grid_groups.contains_key(&id),
            ];
            if groups.iter().filter(|group| **group).count() > 1 {
                return Err(Error("an object has one layout group".into()));
            }
        }
        self.rect_transforms
            .values()
            .try_for_each(RectTransformSettings::validate)?;
        self.canvas_scalers
            .values()
            .try_for_each(CanvasScalerSettings::validate)?;
        use crate::ui_widgets as w;
        self.images
            .values()
            .try_for_each(w::ImageSettings::validate)?;
        self.raw_images
            .values()
            .try_for_each(w::RawImageSettings::validate)?;
        self.texts
            .values()
            .try_for_each(w::TextSettings::validate)?;
        self.rect_masks
            .values()
            .try_for_each(w::RectMask2dSettings::validate)?;
        self.outlines
            .values()
            .chain(self.shadows.values())
            .try_for_each(w::ShadowSettings::validate)?;
        self.selectables
            .values()
            .try_for_each(w::SelectableSettings::validate)?;
        self.buttons
            .values()
            .try_for_each(w::ButtonSettings::validate)?;
        self.toggles
            .values()
            .try_for_each(w::ToggleSettings::validate)?;
        self.sliders
            .values()
            .try_for_each(w::SliderSettings::validate)?;
        self.scrollbars
            .values()
            .try_for_each(w::ScrollbarSettings::validate)?;
        self.scroll_rects
            .values()
            .try_for_each(w::ScrollRectSettings::validate)?;
        self.dropdowns
            .values()
            .try_for_each(w::DropdownSettings::validate)?;
        self.input_fields
            .values()
            .try_for_each(w::InputFieldSettings::validate)?;
        let size_ok = |value: Option<f32>| value.is_none_or(|v| (0.0..=100_000.0).contains(&v));
        let groups_ok = self
            .horizontal_groups
            .values()
            .chain(self.vertical_groups.values())
            .all(|group| padding_ok(&group.padding) && finite(&[group.spacing]));
        let grids_ok = self.grid_groups.values().all(|grid| {
            padding_ok(&grid.padding)
                && grid.cell_size.iter().all(|v| (0.0..=100_000.0).contains(v))
                && finite(&grid.spacing)
                && (1..=1000).contains(&grid.constraint_count)
        });
        let elements_ok = self.layout_elements.values().all(|element| {
            [
                element.min_width,
                element.min_height,
                element.preferred_width,
                element.preferred_height,
                element.flexible_width,
                element.flexible_height,
            ]
            .into_iter()
            .all(size_ok)
        });
        check(
            groups_ok
                && grids_ok
                && elements_ok
                && self
                    .canvas_groups
                    .values()
                    .all(|group| (0.0..=1.0).contains(&group.alpha))
                && self
                    .aspect_fitters
                    .values()
                    .all(|fitter| (0.001..=1000.0).contains(&fitter.ratio)),
            "layout settings",
        )
    }
}

/// A scene object as layout sees it: id, parent id, alive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiNode {
    pub node: u32,
    pub parent: Option<u32>,
    pub alive: bool,
}

/// A laid-out UI object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiRect {
    pub node: u32,
    /// The object it is in; None: the canvas itself.
    pub parent: Option<u32>,
    /// The canvas object it belongs to.
    pub canvas: u32,
    /// Size in canvas units.
    pub size: [f32; 2],
    /// Corners in canvas space (y up, origin at the canvas's lower left):
    /// lower left, lower right, upper right, upper left.
    pub corners: [[f32; 2]; 4],
    /// Corners in screen pixels (y down) for screen-space canvases.
    pub screen: Option<[[f32; 2]; 4]>,
    pub alpha: f32,
    pub interactable: bool,
    pub blocks_raycasts: bool,
    /// Drawing order within its canvas (later on top).
    pub depth: u32,
    /// From its own rectangle to the canvas, for what is in it.
    pub(crate) place: Affine2,
}

impl UiRect {
    /// Screen rectangle `[x, y, width, height]` (pixels, top-left origin)
    /// around its screen corners.
    pub fn screen_bounds(&self) -> Option<[f32; 4]> {
        let corners = self.screen?;
        let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for corner in corners {
            min = min.min(Vec2::from(corner));
            max = max.max(Vec2::from(corner));
        }
        Some([min.x, min.y, max.x - min.x, max.y - min.y])
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasLayout {
    pub node: u32,
    pub settings: CanvasSettings,
    /// Canvas units → screen pixels (1 for world-space canvases).
    pub scale: f32,
    /// Canvas size in canvas units.
    pub size: [f32; 2],
}

/// The UI of a scene for one screen size.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct UiLayout {
    pub screen: [f32; 2],
    pub canvases: Vec<CanvasLayout>,
    pub rects: BTreeMap<u32, UiRect>,
}

#[derive(Debug, Clone, Copy)]
enum Group {
    Horizontal(LayoutGroupSettings),
    Vertical(LayoutGroupSettings),
    Grid(GridLayoutSettings),
}

impl Group {
    fn padding(&self) -> Padding {
        match self {
            Group::Horizontal(group) | Group::Vertical(group) => group.padding,
            Group::Grid(grid) => grid.padding,
        }
    }

    fn alignment(&self) -> Alignment {
        match self {
            Group::Horizontal(group) | Group::Vertical(group) => group.child_alignment,
            Group::Grid(grid) => grid.child_alignment,
        }
    }
}

/// Padding along an axis: (start, total). Start is left or top.
fn padding_axis(padding: Padding, axis: usize) -> (f32, f32) {
    if axis == 0 {
        (padding[0], padding[0] + padding[1])
    } else {
        (padding[2], padding[2] + padding[3])
    }
}

struct Item {
    node: u32,
    parent: Option<usize>,
    children: Vec<usize>,
    rect: RectTransformSettings,
    group: Option<Group>,
    element: Option<LayoutElementSettings>,
    fitter: Option<ContentSizeFitterSettings>,
    aspect: Option<AspectRatioFitterSettings>,
    /// Somebody asks how large its text or picture is.
    measured: bool,
    // Layout sizes per axis.
    min: [f32; 2],
    preferred: [f32; 2],
    flexible: [f32; 2],
    // Results: size and lower-left corner in the parent's rectangle.
    size: [f32; 2],
    position: [f32; 2],
    driven: [bool; 2],
}

/// How large what an object shows wants to be, for groups and Content Size
/// Fitters.
pub trait Sizes {
    /// Its width (axis 0), or its height when it is as wide as `width`.
    fn preferred(&self, node: u32, axis: usize, width: f32) -> f32;
}

/// Nobody knows how large texts and pictures are.
pub struct NoSizes;

impl Sizes for NoSizes {
    fn preferred(&self, _: u32, _: usize, _: f32) -> f32 {
        0.0
    }
}

impl Item {
    /// One whose rectangle is known already.
    fn known(rect: &UiRect) -> Self {
        Self {
            node: rect.node,
            parent: None,
            children: Vec::new(),
            rect: RectTransformSettings::default(),
            group: None,
            element: None,
            fitter: None,
            aspect: None,
            measured: false,
            min: [0.0; 2],
            preferred: [0.0; 2],
            flexible: [0.0; 2],
            size: rect.size,
            position: [0.0; 2],
            driven: [false; 2],
        }
    }
}

struct Solver<'a> {
    items: Vec<Item>,
    sizes: &'a dyn Sizes,
}

impl Solver<'_> {
    /// Children that take part in their parent's layout.
    fn layout_children(&self, index: usize) -> Vec<usize> {
        self.items[index]
            .children
            .iter()
            .copied()
            .filter(|&child| !self.items[child].element.is_some_and(|e| e.ignore_layout))
            .collect()
    }

    /// The (min, preferred, flexible) a parent's group uses for a child.
    fn child_sizes(
        &self,
        child: usize,
        axis: usize,
        group: &LayoutGroupSettings,
    ) -> (f32, f32, f32) {
        let item = &self.items[child];
        let (mut min, mut preferred, mut flexible) = if group.control_child_size[axis] {
            (item.min[axis], item.preferred[axis], item.flexible[axis])
        } else {
            let size = item.rect.size_delta[axis];
            (size, size, 0.0)
        };
        if group.child_force_expand[axis] {
            flexible = flexible.max(1.0);
        }
        if group.use_child_scale[axis] {
            let scale = item.rect.scale[axis];
            min *= scale;
            preferred *= scale;
        }
        (min, preferred.max(min), flexible)
    }

    /// Bottom-up: min, preferred and flexible sizes along `axis`.
    fn calculate(&mut self, index: usize, axis: usize) {
        for child in self.items[index].children.clone() {
            self.calculate(child, axis);
        }
        let item = &self.items[index];
        let (mut min, mut preferred, mut flexible) = (0.0, 0.0, 0.0);
        if let Some(group) = item.group {
            let (_, padding) = padding_axis(group.padding(), axis);
            let children = self.layout_children(index);
            match group {
                Group::Horizontal(settings) | Group::Vertical(settings) => {
                    let along = matches!(group, Group::Horizontal(_)) == (axis == 0);
                    min = padding;
                    preferred = padding;
                    for &child in &children {
                        let (cmin, cpreferred, cflexible) =
                            self.child_sizes(child, axis, &settings);
                        if along {
                            min += cmin + settings.spacing;
                            preferred += cpreferred + settings.spacing;
                            flexible += cflexible;
                        } else {
                            min = f32::max(min, cmin + padding);
                            preferred = f32::max(preferred, cpreferred + padding);
                            flexible = f32::max(flexible, cflexible);
                        }
                    }
                    if along && !children.is_empty() {
                        min -= settings.spacing;
                        preferred -= settings.spacing;
                    }
                    preferred = preferred.max(min);
                }
                Group::Grid(grid) => {
                    let count = children.len() as f32;
                    let cell = grid.cell_size[axis];
                    let spacing = grid.spacing[axis];
                    let lines = |n: f32| padding + (cell + spacing) * n - spacing;
                    if axis == 0 {
                        let (min_columns, preferred_columns) = match grid.constraint {
                            Constraint::FixedColumnCount => {
                                let n = grid.constraint_count as f32;
                                (n, n)
                            }
                            Constraint::FixedRowCount => {
                                let n = (count / grid.constraint_count as f32 - 0.001).ceil();
                                (n, n)
                            }
                            Constraint::Flexible => (1.0, count.sqrt().ceil()),
                        };
                        min = lines(min_columns);
                        preferred = lines(preferred_columns);
                    } else {
                        let rows = match grid.constraint {
                            Constraint::FixedColumnCount => {
                                (count / grid.constraint_count as f32 - 0.001).ceil()
                            }
                            Constraint::FixedRowCount => grid.constraint_count as f32,
                            Constraint::Flexible => {
                                let width = item.size[0];
                                let (_, horizontal) = padding_axis(grid.padding, 0);
                                let columns = ((width - horizontal + grid.spacing[0] + 0.001)
                                    / (grid.cell_size[0] + grid.spacing[0]))
                                    .floor()
                                    .max(1.0);
                                (count / columns).ceil()
                            }
                        };
                        min = lines(rows);
                        preferred = min;
                    }
                }
            }
        }
        if item.measured {
            preferred = preferred.max(self.sizes.preferred(item.node, axis, item.size[0]));
        }
        let item = &mut self.items[index];
        if let Some(element) = item.element {
            let (set_min, set_preferred, set_flexible) = if axis == 0 {
                (
                    element.min_width,
                    element.preferred_width,
                    element.flexible_width,
                )
            } else {
                (
                    element.min_height,
                    element.preferred_height,
                    element.flexible_height,
                )
            };
            min = set_min.unwrap_or(min);
            preferred = set_preferred.unwrap_or(preferred);
            flexible = set_flexible.unwrap_or(flexible);
        }
        item.min[axis] = min;
        item.preferred[axis] = preferred.max(min);
        item.flexible[axis] = flexible;
    }

    /// The size an undriven object takes along `axis` in a parent of
    /// `parent` size (anchors, fitters), and its lower-left corner.
    fn own_rect(&self, index: usize, axis: usize, parent: [f32; 2]) -> (f32, f32) {
        let item = &self.items[index];
        let rect = &item.rect;
        let low = rect.anchor_min[axis] * parent[axis];
        let high = rect.anchor_max[axis] * parent[axis];
        let mut size = high - low + rect.size_delta[axis];
        if let Some(fitter) = item.fitter {
            match if axis == 0 {
                fitter.horizontal
            } else {
                fitter.vertical
            } {
                FitMode::Unconstrained => {}
                FitMode::MinSize => size = item.min[axis],
                FitMode::PreferredSize => size = item.preferred[axis],
            }
        }
        if let Some(aspect) = item.aspect {
            let ratio = aspect.ratio.max(1e-3);
            match (aspect.mode, axis) {
                (AspectMode::WidthControlsHeight, 1) => size = item.size[0] / ratio,
                (AspectMode::HeightControlsWidth, 0) => size = item.size[1] * ratio,
                (AspectMode::FitInParent | AspectMode::EnvelopeParent, _) => {
                    let wide = parent[0] / parent[1].max(1e-3) > ratio;
                    let fit = aspect.mode == AspectMode::FitInParent;
                    let (width, height) = if wide == fit {
                        (parent[1] * ratio, parent[1])
                    } else {
                        (parent[0], parent[0] / ratio)
                    };
                    let size = if axis == 0 { width } else { height };
                    // Centred in the parent.
                    return (size, (parent[axis] - size) * 0.5);
                }
                _ => {}
            }
        }
        let pivot = low + (high - low) * rect.pivot[axis] + rect.anchored_position[axis];
        (size, pivot - size * rect.pivot[axis])
    }

    /// Top-down: sizes and positions along `axis` for `index`'s children.
    fn set(&mut self, index: usize, axis: usize) {
        let parent = self.items[index].size;
        // Children that the group does not drive take their own rectangles.
        let driven: BTreeSet<usize> = match self.items[index].group {
            Some(_) => self.layout_children(index).into_iter().collect(),
            None => BTreeSet::new(),
        };
        for child in self.items[index].children.clone() {
            if !driven.contains(&child) {
                let (size, position) = self.own_rect(child, axis, parent);
                let item = &mut self.items[child];
                item.size[axis] = size;
                item.position[axis] = position;
                item.driven[axis] = false;
            }
        }
        if let Some(group) = self.items[index].group {
            let children = self.layout_children(index);
            let padding = group.padding();
            let alignment = group.alignment().along(axis);
            let (start, total_padding) = padding_axis(padding, axis);
            // Offset of a block needing `required` (without padding).
            let start_offset = |required: f32| {
                let surplus = parent[axis] - (required + total_padding);
                start + surplus * alignment
            };
            let place = |solver: &mut Self, child: usize, inset: f32, size: f32| {
                let item = &mut solver.items[child];
                item.size[axis] = size;
                item.position[axis] = if axis == 0 {
                    inset
                } else {
                    parent[1] - inset - size
                };
                item.driven[axis] = true;
            };
            match group {
                Group::Horizontal(settings) | Group::Vertical(settings) => {
                    let along = matches!(group, Group::Horizontal(_)) == (axis == 0);
                    let mut order = children.clone();
                    if settings.reverse_arrangement {
                        order.reverse();
                    }
                    let item = &self.items[index];
                    if along {
                        let (total_min, total_preferred, total_flexible) =
                            (item.min[axis], item.preferred[axis], item.flexible[axis]);
                        let mut position = start;
                        let mut flexible_share = 0.0;
                        let surplus = parent[axis] - total_preferred;
                        if surplus > 0.0 {
                            if total_flexible == 0.0 {
                                position = start_offset(total_preferred - total_padding);
                            } else {
                                flexible_share = surplus / total_flexible;
                            }
                        }
                        let lerp = if total_min != total_preferred {
                            ((parent[axis] - total_min) / (total_preferred - total_min))
                                .clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        for child in order {
                            let (min, preferred, flexible) =
                                self.child_sizes(child, axis, &settings);
                            let mut size = min + (preferred - min) * lerp;
                            size += flexible * flexible_share;
                            let scale = if settings.use_child_scale[axis] {
                                self.items[child].rect.scale[axis].max(1e-4)
                            } else {
                                1.0
                            };
                            if settings.control_child_size[axis] {
                                place(self, child, position, size / scale);
                            } else {
                                let own = self.items[child].rect.size_delta[axis];
                                let offset = (size - own * scale) * alignment;
                                place(self, child, position + offset, own);
                            }
                            position += size + settings.spacing;
                        }
                    } else {
                        let inner = parent[axis] - total_padding;
                        for child in order {
                            let (min, preferred, flexible) =
                                self.child_sizes(child, axis, &settings);
                            let required = inner.clamp(
                                min,
                                if flexible > 0.0 {
                                    parent[axis]
                                } else {
                                    preferred
                                }
                                .max(min),
                            );
                            let offset = start_offset(required);
                            if settings.control_child_size[axis] {
                                place(self, child, offset, required);
                            } else {
                                let own = self.items[child].rect.size_delta[axis];
                                place(self, child, offset + (required - own) * alignment, own);
                            }
                        }
                    }
                }
                Group::Grid(grid) => {
                    let count = children.len();
                    let [width, height] = parent;
                    let (_, horizontal) = padding_axis(grid.padding, 0);
                    let (_, vertical) = padding_axis(grid.padding, 1);
                    let cells = |size: f32, padding: f32, cell: f32, spacing: f32| {
                        if cell + spacing <= 0.0 {
                            usize::MAX
                        } else {
                            ((size - padding + spacing + 0.001) / (cell + spacing))
                                .floor()
                                .max(1.0) as usize
                        }
                    };
                    let fixed = grid.constraint_count.max(1) as usize;
                    let (columns, rows) = match grid.constraint {
                        Constraint::FixedColumnCount => (fixed, count.div_ceil(fixed).max(1)),
                        Constraint::FixedRowCount => (count.div_ceil(fixed).max(1), fixed),
                        Constraint::Flexible => (
                            cells(width, horizontal, grid.cell_size[0], grid.spacing[0]),
                            cells(height, vertical, grid.cell_size[1], grid.spacing[1]),
                        ),
                    };
                    let (per_line, actual_columns, actual_rows) =
                        if grid.start_axis == Axis::Horizontal {
                            let actual_columns = columns.clamp(1, count.max(1));
                            let most = match grid.constraint {
                                Constraint::FixedRowCount => count.max(1),
                                _ => count.div_ceil(columns.max(1)).max(1),
                            };
                            (columns.max(1), actual_columns, rows.clamp(1, most))
                        } else {
                            let actual_rows = rows.clamp(1, count.max(1));
                            let most = match grid.constraint {
                                Constraint::FixedColumnCount => count.max(1),
                                _ => count.div_ceil(rows.max(1)).max(1),
                            };
                            (rows.max(1), columns.clamp(1, most), actual_rows)
                        };
                    // Cells that go along the lines leave the last of a fixed
                    // number of these empty: some move there, as in Unity.
                    let across = grid.start_axis == Axis::Horizontal;
                    let held = match grid.constraint {
                        Constraint::FixedRowCount if across => fixed,
                        Constraint::FixedColumnCount if !across => fixed,
                        _ => 0,
                    };
                    let lines = count.div_ceil(per_line);
                    let mut moved = 0;
                    if count > held && lines < held {
                        moved = held - lines;
                        moved += moved.checked_div(per_line - 1).unwrap_or(0);
                        moved += usize::from(count % per_line == 1);
                    }
                    let required = if axis == 0 {
                        actual_columns as f32 * grid.cell_size[0]
                            + (actual_columns as f32 - 1.0) * grid.spacing[0]
                    } else {
                        actual_rows as f32 * grid.cell_size[1]
                            + (actual_rows as f32 - 1.0) * grid.spacing[1]
                    };
                    let offset = start_offset(required);
                    let corner = grid.start_corner as usize;
                    for (i, child) in children.into_iter().enumerate() {
                        let (along, line) = match count - i <= moved {
                            true => (0, held.saturating_sub(count - i)),
                            false => (i % per_line, i / per_line),
                        };
                        let (mut column, mut row) = match across {
                            true => (along, line),
                            false => (line, along),
                        };
                        if corner % 2 == 1 {
                            column = actual_columns.saturating_sub(1 + column);
                        }
                        if corner / 2 == 1 {
                            row = actual_rows.saturating_sub(1 + row);
                        }
                        let line = if axis == 0 { column } else { row } as f32;
                        let cell = grid.cell_size[axis];
                        place(
                            self,
                            child,
                            offset + (cell + grid.spacing[axis]) * line,
                            cell,
                        );
                    }
                }
            }
        }
        let children = std::mem::take(&mut self.items[index].children);
        for &child in &children {
            self.set(child, axis);
        }
        self.items[index].children = children;
    }
}

/// Lay out every canvas of a scene for a screen of `screen` pixels.
/// `nodes` are the scene's objects in hierarchy order (siblings in their
/// order); `world` gives a world-space canvas object's world matrix.
pub fn layout(components: &UiComponents, nodes: &[UiNode], screen: [f32; 2]) -> UiLayout {
    layout_placed(components, nodes, screen, &BTreeMap::new(), &NoSizes)
}

/// [`layout`] with other rectangles for some objects, such as the handle of
/// a slider, and with the sizes of texts and pictures.
pub fn layout_placed(
    components: &UiComponents,
    nodes: &[UiNode],
    screen: [f32; 2],
    places: &BTreeMap<u32, RectTransformSettings>,
    sizes: &dyn Sizes,
) -> UiLayout {
    let mut out = UiLayout {
        screen,
        ..UiLayout::default()
    };
    let mut rects_of = Vec::new();
    if components.canvases.is_empty() || !(screen[0] >= 1.0 && screen[1] >= 1.0) {
        return out;
    }
    let alive: BTreeMap<u32, &UiNode> = nodes
        .iter()
        .filter(|node| node.alive)
        .map(|node| (node.node, node))
        .collect();
    let children = children_of(nodes);
    // Outermost canvases only: a canvas inside another is laid out as part
    // of it (Unity's nested canvases share their root's scaling).
    let roots: Vec<u32> = components
        .canvases
        .keys()
        .copied()
        .filter(|&id| alive.contains_key(&id))
        .filter(|&id| {
            let mut current = alive.get(&id).and_then(|node| node.parent);
            let mut steps = 0;
            while let Some(parent) = current {
                if components.canvases.contains_key(&parent) {
                    return false;
                }
                steps += 1;
                if steps > 256 {
                    break;
                }
                current = alive.get(&parent).and_then(|node| node.parent);
            }
            true
        })
        .collect();
    for root in roots {
        let settings = components.canvases[&root];
        let world = settings.render_mode == RenderMode::WorldSpace;
        let scale = if world {
            1.0
        } else {
            components
                .canvas_scalers
                .get(&root)
                .map_or(1.0, |scaler| scaler.factor(screen))
        };
        let size = if world {
            places
                .get(&root)
                .or_else(|| components.rect_transforms.get(&root))
                .copied()
                .unwrap_or_default()
                .size_delta
                .map(|v| v.max(0.0))
        } else {
            [screen[0] / scale, screen[1] / scale]
        };
        out.canvases.push(CanvasLayout {
            node: root,
            settings,
            scale,
            size,
        });
        let canvas = CanvasLayout {
            node: root,
            settings,
            scale,
            size,
        };
        let tree = Tree {
            components,
            children: &children,
            places,
            sizes,
            screen,
        };
        let rects = tree.solve(&canvas, root, None);
        rects_of.extend(rects.into_iter().map(|rect| (rect.node, rect)));
    }
    // All at once: that is quicker than one by one.
    out.rects = rects_of.into_iter().collect();
    out
}

/// The objects in each object, in their order.
pub(crate) fn children_of(nodes: &[UiNode]) -> IdMap<Vec<u32>> {
    let mut children: IdMap<Vec<u32>> = IdMap::default();
    for node in nodes.iter().filter(|node| node.alive) {
        if let Some(parent) = node.parent {
            children.entry(parent).or_default().push(node.node);
        }
    }
    children
}

/// What the objects of a canvas are laid out by.
pub(crate) struct Tree<'a> {
    pub components: &'a UiComponents,
    pub children: &'a IdMap<Vec<u32>>,
    pub places: &'a BTreeMap<u32, RectTransformSettings>,
    pub sizes: &'a dyn Sizes,
    pub screen: [f32; 2],
}

impl Tree<'_> {
    fn group(&self, node: u32) -> Option<Group> {
        let ui = self.components;
        let row = ui.horizontal_groups.get(&node);
        let column = || ui.vertical_groups.get(&node);
        let grid = || ui.grid_groups.get(&node);
        row.map(|own| Group::Horizontal(*own))
            .or_else(|| column().map(|own| Group::Vertical(*own)))
            .or_else(|| grid().map(|own| Group::Grid(*own)))
    }

    /// An object that moved and everything in it, as long as nobody else is
    /// placed by it: a group places all of its children. None: it is not in
    /// the layout, or others move too.
    pub fn again(&self, layout: &UiLayout, node: u32) -> Option<Vec<UiRect>> {
        let rect = layout.rects.get(&node)?;
        let parent = layout.rects.get(&rect.parent?)?;
        if self.group(parent.node).is_some() {
            return None;
        }
        let canvas = layout.canvases.iter().find(|own| own.node == rect.canvas)?;
        let rects = self.solve(canvas, node, Some((parent, rect.depth)));
        Some(rects)
    }

    /// The rectangles of `start` and everything in it: of a whole canvas, or
    /// in a parent that is known, from a place in the drawing order on.
    fn solve(
        &self,
        canvas: &CanvasLayout,
        start: u32,
        within: Option<(&UiRect, u32)>,
    ) -> Vec<UiRect> {
        let (components, places, screen) = (self.components, self.places, self.screen);
        let world = canvas.settings.render_mode == RenderMode::WorldSpace;
        let (root, scale, settings) = (canvas.node, canvas.scale, canvas.settings);
        // Collect the tree, depth first in sibling order.
        let mut solver = Solver {
            items: Vec::new(),
            sizes: self.sizes,
        };
        let mut stack = vec![(start, None::<usize>)];
        if let Some((parent, _)) = within {
            solver.items.push(Item::known(parent));
            stack = vec![(start, Some(0))];
        }
        // Whether anything but rectangles in rectangles is there.
        let mut simple = true;
        while let Some((node, parent)) = stack.pop() {
            if solver.items.len() >= MAX_UI_OBJECTS {
                break;
            }
            let index = solver.items.len();
            let group = self.group(node);
            let fitter = components.content_fitters.get(&node).copied();
            let fits = fitter.is_some_and(|own| {
                [own.horizontal, own.vertical].contains(&FitMode::PreferredSize)
            });
            // A row or a column that gives its children their sizes.
            let grouped = parent.is_some_and(|parent| match &solver.items[parent].group {
                Some(Group::Horizontal(own) | Group::Vertical(own)) => {
                    own.control_child_size != [false; 2]
                }
                _ => false,
            });
            let aspect = components.aspect_fitters.get(&node).copied();
            simple &= group.is_none() && fitter.is_none() && aspect.is_none();
            let shows =
                || components.texts.contains_key(&node) || components.images.contains_key(&node);
            solver.items.push(Item {
                measured: (fits || grouped) && shows(),
                node,
                parent,
                children: Vec::new(),
                rect: places
                    .get(&node)
                    .or_else(|| components.rect_transforms.get(&node))
                    .copied()
                    .unwrap_or_default(),
                group,
                element: components.layout_elements.get(&node).copied(),
                fitter,
                aspect,
                min: [0.0; 2],
                preferred: [0.0; 2],
                flexible: [0.0; 2],
                size: [0.0; 2],
                position: [0.0; 2],
                driven: [false; 2],
            });
            if let Some(parent) = parent {
                solver.items[parent].children.push(index);
            }
            for &child in self.children.get(&node).into_iter().flatten().rev() {
                stack.push((child, Some(index)));
            }
        }
        // Children were pushed in reverse; restore sibling order.
        for item in &mut solver.items {
            item.children.sort_unstable();
        }
        if within.is_none() {
            solver.items[0].size = canvas.size;
        }
        // Two passes: fitters reading the other axis see settled sizes.
        for _ in 0..if simple { 1 } else { 2 } {
            for axis in 0..2 {
                if !simple {
                    solver.calculate(0, axis);
                }
                solver.set(0, axis);
            }
        }
        // World placement: chain each object's 2D transform from the canvas.
        let mut out = Vec::with_capacity(solver.items.len());
        let mut matrices = vec![Affine2::IDENTITY; solver.items.len()];
        let mut groups = vec![(1.0_f32, true, true); solver.items.len()];
        let mut first = 0;
        if let Some((parent, _)) = within {
            matrices[0] = parent.place;
            groups[0] = (parent.alpha, parent.interactable, parent.blocks_raycasts);
            first = 1;
        }
        for index in first..solver.items.len() {
            let item = &solver.items[index];
            let parent = item
                .parent
                .map_or(Affine2::IDENTITY, |parent| matrices[parent]);
            let local = if index == 0 {
                Affine2::IDENTITY
            } else {
                let pivot = Vec2::new(
                    item.size[0] * item.rect.pivot[0],
                    item.size[1] * item.rect.pivot[1],
                );
                Affine2::from_translation(Vec2::from(item.position) + pivot)
                    * Affine2::from_angle(item.rect.rotation.to_radians())
                    * Affine2::from_scale(Vec2::from(item.rect.scale))
                    * Affine2::from_translation(-pivot)
            };
            matrices[index] = parent * local;
            let inherited = item
                .parent
                .map_or((1.0, true, true), |parent| groups[parent]);
            groups[index] = match components.canvas_groups.get(&item.node) {
                Some(group) if group.ignore_parent_groups => {
                    (group.alpha, group.interactable, group.blocks_raycasts)
                }
                Some(group) => (
                    inherited.0 * group.alpha,
                    inherited.1 && group.interactable,
                    inherited.2 && group.blocks_raycasts,
                ),
                None => inherited,
            };
            let [w, h] = item.size;
            let corners = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].map(|corner| {
                matrices[index]
                    .transform_point2(Vec2::from(corner))
                    .to_array()
            });
            let screen_corners = (!world).then(|| {
                corners.map(|[x, y]| {
                    let mut point = [x * scale, screen[1] - y * scale];
                    if settings.pixel_perfect {
                        point = point.map(f32::round);
                    }
                    point
                })
            });
            let above = item.parent.map(|parent| solver.items[parent].node);
            out.push(UiRect {
                node: item.node,
                parent: above,
                canvas: root,
                size: item.size,
                corners,
                screen: screen_corners,
                alpha: groups[index].0,
                interactable: groups[index].1,
                blocks_raycasts: groups[index].2,
                depth: within.map_or(0, |(_, depth)| depth - 1) + index as u32,
                place: matrices[index],
            });
        }
        out
    }
}

fn inside(point: Vec2, corners: &[[f32; 2]; 4]) -> bool {
    // Convex quad: the point is on the same side of every edge.
    let mut sign = 0.0;
    for i in 0..4 {
        let a = Vec2::from(corners[i]);
        let b = Vec2::from(corners[(i + 1) % 4]);
        let cross = (b - a).perp_dot(point - a);
        if cross.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

impl UiLayout {
    /// The topmost UI object under a screen point (pixels) on the canvases
    /// `canvases` accepts, among those `candidate` accepts and whose
    /// Canvas Group blocks raycasts. `candidate` is also told whether the
    /// point is in the rectangle of another object, such as a mask. Higher sort order first, then later
    /// objects (drawn on top) first.
    pub fn hit_screen(
        &self,
        point: [f32; 2],
        canvases: impl Fn(u32) -> bool,
        candidate: impl Fn(u32, &dyn Fn(u32) -> bool) -> bool,
    ) -> Option<u32> {
        let mut order: Vec<&CanvasLayout> = self
            .canvases
            .iter()
            .filter(|canvas| canvas.settings.render_mode != RenderMode::WorldSpace)
            .filter(|canvas| canvases(canvas.node))
            .collect();
        order.sort_by_key(|canvas| std::cmp::Reverse(canvas.settings.sort_order));
        let point = Vec2::from(point);
        for canvas in order {
            let mut rects: Vec<&UiRect> = self
                .rects
                .values()
                .filter(|rect| rect.canvas == canvas.node && rect.node != canvas.node)
                .filter(|rect| rect.blocks_raycasts)
                .filter(|rect| rect.screen.is_some_and(|corners| inside(point, &corners)))
                .collect();
            rects.sort_by_key(|rect| std::cmp::Reverse(rect.depth));
            // Whether it takes the pointer is asked last: that goes up its
            // parents.
            let within = |node: u32| {
                let corners = self.rects.get(&node).and_then(|rect| rect.screen);
                corners.is_some_and(|corners| inside(point, &corners))
            };
            let mut rects = rects.into_iter();
            if let Some(rect) = rects.find(|rect| candidate(rect.node, &within)) {
                return Some(rect.node);
            }
        }
        None
    }

    /// The topmost UI object of a world-space canvas hit by a ray, with the
    /// distance. `world` is the canvas object's world matrix.
    pub fn hit_world(
        &self,
        canvas: u32,
        world: glam::Mat4,
        origin: Vec3,
        direction: Vec3,
        candidate: impl Fn(u32, &dyn Fn(u32) -> bool) -> bool,
    ) -> Option<(u32, f32)> {
        let layout = self.canvases.iter().find(|item| item.node == canvas)?;
        if layout.settings.render_mode != RenderMode::WorldSpace {
            return None;
        }
        let root = self.rects.get(&canvas)?;
        // The canvas plane: the object's local XY, its rectangle centred on
        // the pivot of the canvas's own Rect Transform (taken as 0.5).
        let normal = world.z_axis.truncate().normalize_or_zero();
        let centre = world.w_axis.truncate();
        let denominator = normal.dot(direction);
        if denominator.abs() < 1e-6 {
            return None;
        }
        let distance = normal.dot(centre - origin) / denominator;
        if distance <= 0.0 {
            return None;
        }
        let local = world
            .inverse()
            .transform_point3(origin + direction * distance);
        let point = Vec2::new(local.x + root.size[0] * 0.5, local.y + root.size[1] * 0.5);
        let mut rects: Vec<&UiRect> = self
            .rects
            .values()
            .filter(|rect| rect.canvas == canvas && rect.node != canvas)
            .filter(|rect| rect.blocks_raycasts && inside(point, &rect.corners))
            .collect();
        rects.sort_by_key(|rect| std::cmp::Reverse(rect.depth));
        let within = |node: u32| {
            let rect = self.rects.get(&node);
            rect.is_some_and(|rect| inside(point, &rect.corners))
        };
        rects
            .into_iter()
            .find(|rect| candidate(rect.node, &within))
            .map(|rect| (rect.node, distance))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nodes(list: &[(u32, Option<u32>)]) -> Vec<UiNode> {
        list.iter()
            .map(|&(node, parent)| UiNode {
                node,
                parent,
                alive: true,
            })
            .collect()
    }

    fn rect(components: &mut UiComponents, id: u32, settings: Value) {
        components
            .set(id, UiComponentKind::RectTransform, Some(Some(settings)))
            .unwrap();
    }

    fn bounds(layout: &UiLayout, id: u32) -> [f32; 4] {
        layout.rects[&id]
            .screen_bounds()
            .unwrap()
            .map(|v| (v * 100.0).round() / 100.0)
    }

    #[test]
    fn anchors_pivots_and_the_scaler_place_rectangles() {
        let mut ui = UiComponents::default();
        ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        // A 200×100 box pinned to the top-right corner, 10 px in.
        rect(
            &mut ui,
            2,
            json!({"anchor_min": [1, 1], "anchor_max": [1, 1], "pivot": [1, 1],
            "anchored_position": [-10, -10], "size_delta": [200, 100]}),
        );
        // Stretched over the bottom half with 20 px margins.
        rect(
            &mut ui,
            3,
            json!({"anchor_min": [0, 0], "anchor_max": [1, 0.5],
            "size_delta": [-40, -40]}),
        );
        let tree = nodes(&[(1, None), (2, Some(1)), (3, Some(1))]);
        let layout = layout(&ui, &tree, [800.0, 600.0]);
        assert_eq!(bounds(&layout, 2), [590.0, 10.0, 200.0, 100.0]);
        assert_eq!(bounds(&layout, 3), [20.0, 320.0, 760.0, 260.0]);
        // Scale With Screen Size: a 1600×1200 screen with an 800×600
        // reference doubles everything.
        ui.set(
            1,
            UiComponentKind::CanvasScaler,
            Some(Some(
                json!({"mode": "scale_with_screen_size", "reference_resolution": [800, 600]}),
            )),
        )
        .unwrap();
        let layout = super::layout(&ui, &tree, [1600.0, 1200.0]);
        assert_eq!(layout.canvases[0].scale, 2.0);
        assert_eq!(bounds(&layout, 2), [1180.0, 20.0, 400.0, 200.0]);
        ui.validate(|_| true).unwrap();
        assert!(ui
            .clone()
            .set(5, UiComponentKind::CanvasScaler, Some(None))
            .is_ok());
        let mut lonely = ui.clone();
        lonely
            .set(5, UiComponentKind::CanvasScaler, Some(None))
            .unwrap();
        assert!(
            lonely.validate(|_| true).is_err(),
            "a scaler needs a canvas"
        );
        let mut two = ui.clone();
        two.set(3, UiComponentKind::HorizontalLayoutGroup, Some(None))
            .unwrap();
        two.set(3, UiComponentKind::GridLayoutGroup, Some(None))
            .unwrap();
        assert!(two.validate(|_| true).is_err(), "one layout group");
        assert!(ui
            .set(
                4,
                UiComponentKind::RectTransform,
                Some(Some(
                    json!({"anchor_min": [0.8, 0], "anchor_max": [0.2, 1]})
                ))
            )
            .and_then(|_| ui.validate(|_| true))
            .is_err());
    }

    #[test]
    fn horizontal_and_vertical_groups_share_space_like_unity() {
        let mut ui = UiComponents::default();
        ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        // A 400×100 bar at the top-left with three buttons.
        rect(
            &mut ui,
            2,
            json!({"anchor_min": [0, 1], "anchor_max": [0, 1], "pivot": [0, 1],
            "size_delta": [400, 100]}),
        );
        ui.set(
            2,
            UiComponentKind::HorizontalLayoutGroup,
            Some(Some(json!({"padding": [10, 10, 5, 5], "spacing": 10,
                "control_child_size": [true, true], "child_force_expand": [false, true]}))),
        )
        .unwrap();
        // The middle one prefers 160 wide; the others take the rest.
        ui.set(
            4,
            UiComponentKind::LayoutElement,
            Some(Some(json!({"preferred_width": 160}))),
        )
        .unwrap();
        for id in [3, 5] {
            ui.set(
                id,
                UiComponentKind::LayoutElement,
                Some(Some(json!({"flexible_width": 1}))),
            )
            .unwrap();
        }
        let tree = nodes(&[
            (1, None),
            (2, Some(1)),
            (3, Some(2)),
            (4, Some(2)),
            (5, Some(2)),
        ]);
        let layout = layout(&ui, &tree, [800.0, 600.0]);
        // 400 − 20 padding − 20 spacing = 360: 160 fixed, 100 each grows.
        assert_eq!(bounds(&layout, 3), [10.0, 5.0, 100.0, 90.0]);
        assert_eq!(bounds(&layout, 4), [120.0, 5.0, 160.0, 90.0]);
        assert_eq!(bounds(&layout, 5), [290.0, 5.0, 100.0, 90.0]);
        // Vertical, not controlling sizes, centred: children keep 100×100.
        let mut column = UiComponents::default();
        column.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        rect(
            &mut column,
            2,
            json!({"anchor_min": [0, 0], "anchor_max": [0, 0], "pivot": [0, 0],
            "size_delta": [300, 500]}),
        );
        column
            .set(
                2,
                UiComponentKind::VerticalLayoutGroup,
                Some(Some(
                    json!({"spacing": 20, "child_alignment": "middle_center",
                    "child_force_expand": [false, false]}),
                )),
            )
            .unwrap();
        let tree = nodes(&[(1, None), (2, Some(1)), (3, Some(2)), (4, Some(2))]);
        let layout = super::layout(&column, &tree, [800.0, 600.0]);
        // 220 tall block centred in 500: starts 140 down from the top.
        assert_eq!(bounds(&layout, 3), [100.0, 240.0, 100.0, 100.0]);
        assert_eq!(bounds(&layout, 4), [100.0, 360.0, 100.0, 100.0]);
    }

    #[test]
    fn grids_fitters_and_canvas_groups() {
        let mut ui = UiComponents::default();
        ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        rect(
            &mut ui,
            2,
            json!({"anchor_min": [0, 1], "anchor_max": [0, 1], "pivot": [0, 1],
            "size_delta": [250, 0]}),
        );
        ui.set(
            2,
            UiComponentKind::GridLayoutGroup,
            Some(Some(json!({"cell_size": [100, 50], "spacing": [10, 10]}))),
        )
        .unwrap();
        // The grid grows to its rows: 5 items, 2 columns fit in 250 → 3 rows.
        ui.set(
            2,
            UiComponentKind::ContentSizeFitter,
            Some(Some(json!({"vertical": "preferred_size"}))),
        )
        .unwrap();
        ui.set(
            2,
            UiComponentKind::CanvasGroup,
            Some(Some(json!({"alpha": 0.5, "blocks_raycasts": false}))),
        )
        .unwrap();
        let mut list = vec![(1, None), (2, Some(1))];
        list.extend((3..8).map(|id| (id, Some(2))));
        let tree = nodes(&list);
        let layout = layout(&ui, &tree, [800.0, 600.0]);
        assert_eq!(bounds(&layout, 2), [0.0, 0.0, 250.0, 170.0]);
        assert_eq!(bounds(&layout, 3), [0.0, 0.0, 100.0, 50.0]);
        assert_eq!(bounds(&layout, 4), [110.0, 0.0, 100.0, 50.0]);
        assert_eq!(bounds(&layout, 7), [0.0, 120.0, 100.0, 50.0]);
        assert_eq!(layout.rects[&5].alpha, 0.5);
        assert!(!layout.rects[&5].blocks_raycasts);
        // Nothing under the grid takes the pointer (its group blocks none).
        assert_eq!(layout.hit_screen([20.0, 20.0], |_| true, |_, _| true), None);
        // An aspect fitter fits 16:9 inside the 800×600 screen, centred.
        let mut fit = UiComponents::default();
        fit.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
        fit.set(
            2,
            UiComponentKind::AspectRatioFitter,
            Some(Some(json!({"mode": "fit_in_parent", "ratio": 1.7777778}))),
        )
        .unwrap();
        let layout = super::layout(&fit, &nodes(&[(1, None), (2, Some(1))]), [800.0, 600.0]);
        assert_eq!(bounds(&layout, 2), [0.0, 75.0, 800.0, 450.0]);
        assert_eq!(
            layout.hit_screen([400.0, 300.0], |_| true, |_, _| true),
            Some(2)
        );
        assert_eq!(
            layout.hit_screen([400.0, 10.0], |_| true, |_, _| true),
            None
        );
    }

    /// Nine cells in four columns are in four, whichever way they go.
    #[test]
    fn a_fixed_number_of_columns_is_kept() {
        for (constraint, axis) in [
            ("fixed_column_count", "horizontal"),
            ("fixed_column_count", "vertical"),
            ("fixed_row_count", "horizontal"),
            ("fixed_row_count", "vertical"),
        ] {
            for (count, lines) in [(9, 4), (3, 3), (10, 4), (16, 4), (5, 4)] {
                let mut ui = UiComponents::default();
                ui.set(1, UiComponentKind::Canvas, Some(None)).unwrap();
                rect(&mut ui, 2, json!({"size_delta": [500, 500]}));
                let grid = json!({"cell_size": [10, 10], "constraint": constraint,
                    "constraint_count": 4, "start_axis": axis});
                ui.set(2, UiComponentKind::GridLayoutGroup, Some(Some(grid)))
                    .unwrap();
                let mut list = vec![(1, None), (2, Some(1))];
                list.extend((0..count).map(|at| (at + 3, Some(2))));
                let layout = layout(&ui, &nodes(&list), [800.0, 600.0]);
                let places: BTreeSet<[i32; 2]> = (0..count)
                    .map(|at| bounds(&layout, at + 3))
                    .map(|[x, y, ..]| [x as i32, y as i32])
                    .collect();
                assert_eq!(places.len(), count as usize, "no two at one place");
                let side = usize::from(constraint == "fixed_row_count");
                let own: BTreeSet<i32> = places.iter().map(|place| place[side]).collect();
                assert_eq!(own.len(), lines, "{count} {constraint} {axis}");
            }
        }
    }

    #[test]
    fn world_canvases_are_hit_by_rays() {
        let mut ui = UiComponents::default();
        ui.set(
            1,
            UiComponentKind::Canvas,
            Some(Some(json!({"render_mode": "world_space"}))),
        )
        .unwrap();
        rect(&mut ui, 1, json!({"size_delta": [4, 2]}));
        rect(
            &mut ui,
            2,
            json!({"anchor_min": [0, 0], "anchor_max": [0.5, 1], "size_delta": [0, 0]}),
        );
        let layout = layout(&ui, &nodes(&[(1, None), (2, Some(1))]), [800.0, 600.0]);
        let world = glam::Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0));
        // The left half (x −2…0 in the canvas plane) is object 2.
        let hit = layout.hit_world(
            1,
            world,
            Vec3::ZERO,
            Vec3::new(-0.2, 0.0, -1.0).normalize(),
            |_, _| true,
        );
        assert_eq!(hit.map(|hit| hit.0), Some(2));
        let miss = layout.hit_world(
            1,
            world,
            Vec3::ZERO,
            Vec3::new(0.2, 0.0, -1.0).normalize(),
            |_, _| true,
        );
        assert_eq!(miss, None);
    }
}
