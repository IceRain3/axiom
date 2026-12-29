//! Ready elements of the interface: a button with its picture and caption, a
//! slider with its parts, a list that scrolls. Everything is linked, as in
//! Unity's UI menu.
use crate::i18n::t;
use axiom_core::{Error, Result};
use axiom_project::{Project, UiComponentKind as Kind};
use axiom_scene::{Node, Transform};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    Text,
    Image,
    Button,
    Toggle,
    Slider,
    Scrollbar,
    ScrollView,
    Dropdown,
    InputField,
    Panel,
}

impl Element {
    pub const ALL: [Self; 10] = [
        Self::Text,
        Self::Image,
        Self::Button,
        Self::Toggle,
        Self::Slider,
        Self::Scrollbar,
        Self::ScrollView,
        Self::Dropdown,
        Self::InputField,
        Self::Panel,
    ];

    /// Of the object, and of the type in commands: `scroll_view`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Button => "Button",
            Self::Toggle => "Toggle",
            Self::Slider => "Slider",
            Self::Scrollbar => "Scrollbar",
            Self::ScrollView => "Scroll View",
            Self::Dropdown => "Dropdown",
            Self::InputField => "Input Field",
            Self::Panel => "Panel",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        let same = |own: &Self| own.name().replace(' ', "_").eq_ignore_ascii_case(name);
        Self::ALL.into_iter().find(same)
    }
}

/// An object of an element: its name, the one it is in, and its components.
/// A string like "#2" in their settings is the third object.
struct Part {
    name: &'static str,
    parent: usize,
    parts: Vec<(Kind, Value)>,
}

fn part(name: &'static str, parent: usize, rect: Value) -> Part {
    Part {
        name,
        parent,
        parts: vec![(Kind::RectTransform, rect)],
    }
}

impl Part {
    fn with(mut self, kind: Kind, settings: Value) -> Self {
        self.parts.push((kind, settings));
        self
    }
}

/// In the middle of its parent.
fn sized(width: f32, height: f32) -> Value {
    json!({ "size_delta": [width, height] })
}

/// From edge to edge between these anchors, with room left, below, right and
/// above.
fn between(min: [f32; 2], max: [f32; 2], [left, below, right, above]: [f32; 4]) -> Value {
    json!({"anchor_min": min, "anchor_max": max, "size_delta": [-left - right, -below - above],
        "anchored_position": [(left - right) * 0.5, (below - above) * 0.5]})
}

fn filled(room: [f32; 4]) -> Value {
    between([0.0; 2], [1.0; 2], room)
}

const INK: [f32; 4] = [0.2, 0.2, 0.2, 1.0];
const GROUND: [f32; 4] = [0.75, 0.75, 0.75, 1.0];

fn color(color: [f32; 4]) -> Value {
    json!({ "color": color })
}

fn words(text: &str, alignment: &str) -> Value {
    json!({"text": text, "color": INK, "alignment": alignment})
}

fn parts(element: Element) -> Vec<Part> {
    let white = || color([1.0; 4]);
    match element {
        Element::Text => {
            let text = words(&t("New Text"), "upper_left");
            vec![part("", 0, sized(160.0, 30.0)).with(Kind::Text, text)]
        }
        Element::Image => vec![part("", 0, sized(100.0, 100.0)).with(Kind::Image, white())],
        Element::Panel => {
            let glass = color([1.0, 1.0, 1.0, 0.4]);
            vec![part("", 0, filled([0.0; 4])).with(Kind::Image, glass)]
        }
        Element::Button => vec![
            part("", 0, sized(160.0, 30.0))
                .with(Kind::Image, white())
                .with(Kind::Button, json!({})),
            part("Text", 0, filled([0.0; 4]))
                .with(Kind::Text, words(&t("Button"), "middle_center")),
        ],
        Element::Toggle => {
            let left = |size: f32, x: f32| {
                json!({"anchor_min": [0, 1], "anchor_max": [0, 1],
                    "anchored_position": [x, -10], "size_delta": [size, size]})
            };
            vec![
                part("", 0, sized(160.0, 20.0)).with(
                    Kind::Toggle,
                    json!({"selectable": {"target_graphic": "#1"}, "graphic": "#2", "is_on": true}),
                ),
                part("Background", 0, left(20.0, 10.0)).with(Kind::Image, white()),
                part("Checkmark", 1, sized(12.0, 12.0)).with(Kind::Image, color(INK)),
                part("Label", 0, filled([25.0, 0.0, 0.0, 0.0]))
                    .with(Kind::Text, words(&t("Toggle"), "middle_left")),
            ]
        }
        Element::Slider => vec![
            part("", 0, sized(160.0, 20.0)).with(
                Kind::Slider,
                json!({"selectable": {"target_graphic": "#5"}, "fill_rect": "#3",
                    "handle_rect": "#5"}),
            ),
            part("Background", 0, between([0.0, 0.25], [1.0, 0.75], [0.0; 4]))
                .with(Kind::Image, color(GROUND)),
            part(
                "Fill Area",
                0,
                between([0.0, 0.25], [1.0, 0.75], [5.0, 0.0, 15.0, 0.0]),
            ),
            part("Fill", 2, sized(10.0, 0.0)).with(Kind::Image, white()),
            part("Handle Slide Area", 0, filled([10.0, 0.0, 10.0, 0.0])),
            part("Handle", 4, sized(20.0, 0.0)).with(Kind::Image, white()),
        ],
        Element::Scrollbar => bar(0, sized(160.0, 20.0), "left_to_right"),
        Element::ScrollView => {
            let mut parts = vec![
                part("", 0, sized(200.0, 200.0))
                    .with(Kind::Image, color([1.0, 1.0, 1.0, 0.4]))
                    .with(
                        Kind::ScrollRect,
                        json!({"content": "#2", "viewport": "#1", "horizontal": false,
                            "vertical_scrollbar": "#3", "movement_type": "clamped",
                            "scroll_sensitivity": 1.0}),
                    ),
                part("Viewport", 0, filled([0.0, 0.0, 20.0, 0.0]))
                    .with(Kind::RectMask2d, json!({})),
                part(
                    "Content",
                    1,
                    json!({"anchor_min": [0, 1], "anchor_max": [1, 1], "pivot": [0, 1],
                        "size_delta": [0, 300]}),
                ),
            ];
            let side = json!({"anchor_min": [1, 0], "anchor_max": [1, 1], "pivot": [1, 1],
                "size_delta": [20, 0]});
            let mut own = bar(3, side, "bottom_to_top");
            own[0].name = "Scrollbar Vertical";
            parts.extend(own);
            parts
        }
        Element::Dropdown => {
            let options = [1, 2, 3].map(|at| format!("{} {at}", t("Option")));
            vec![
                part("", 0, sized(160.0, 30.0))
                    .with(Kind::Image, white())
                    .with(
                        Kind::Dropdown,
                        json!({"caption_text": "#1", "options": options}),
                    ),
                part("Label", 0, filled([10.0, 0.0, 25.0, 0.0]))
                    .with(Kind::Text, words("", "middle_left")),
                part(
                    "Arrow",
                    0,
                    between([1.0, 0.0], [1.0, 1.0], [-25.0, 0.0, 5.0, 0.0]),
                )
                .with(Kind::Text, words("▼", "middle_center")),
            ]
        }
        Element::InputField => {
            let mut hint = words(&t("Enter text..."), "middle_left");
            hint["color"] = json!([0.2, 0.2, 0.2, 0.5]);
            let room = || filled([10.0, 6.0, 10.0, 6.0]);
            vec![
                part("", 0, sized(160.0, 30.0))
                    .with(Kind::Image, white())
                    .with(
                        Kind::InputField,
                        json!({"text_component": "#2", "placeholder": "#1"}),
                    ),
                part("Placeholder", 0, room()).with(Kind::Text, hint),
                part("Text", 0, room()).with(Kind::Text, words("", "middle_left")),
            ]
        }
    }
}

/// A scroll bar whose first object has this number.
fn bar(first: usize, rect: Value, direction: &str) -> Vec<Part> {
    let handle = format!("#{}", first + 2);
    vec![
        part("", 0, rect).with(Kind::Image, color(GROUND)).with(
            Kind::Scrollbar,
            json!({"selectable": {"target_graphic": handle}, "handle_rect": handle,
                "direction": direction}),
        ),
        part("Sliding Area", first, filled([0.0; 4])),
        part("Handle", first + 1, sized(20.0, 20.0)).with(Kind::Image, color([1.0; 4])),
    ]
}

/// The numbers of the objects instead of "#0", "#1"…
fn link(value: &mut Value, ids: &[u32]) {
    match value {
        Value::String(text) => {
            let own = text.strip_prefix('#').and_then(|at| at.parse().ok());
            if let Some(id) = own.and_then(|at: usize| ids.get(at)) {
                *value = json!(id);
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|value| link(value, ids)),
        Value::Object(all) => all.values_mut().for_each(|value| link(value, ids)),
        _ => {}
    }
}

/// Put an element into a parent that is on a canvas. Returns its object.
pub fn add(project: &mut Project, element: Element, parent: u32) -> Result<u32> {
    let parts = parts(element);
    let mut ids = Vec::with_capacity(parts.len());
    for _ in &parts {
        let id = project.high_id.checked_add(1);
        project.high_id = id.ok_or_else(|| Error("node IDs exhausted".into()))?;
        ids.push(project.high_id);
    }
    for (at, part) in parts.into_iter().enumerate() {
        let id = ids[at];
        project.empty_nodes.insert(id);
        project.scene.nodes.push(Node {
            id,
            name: match at {
                0 => format!("{} {id}", t(element.name())),
                _ => part.name.to_owned(),
            },
            parent: Some(if at == 0 { parent } else { ids[part.parent] }),
            transform: Transform::default(),
            asset: None,
        });
        for (kind, mut settings) in part.parts {
            link(&mut settings, &ids);
            project.ui.set(id, kind, Some(Some(settings)))?;
        }
    }
    Ok(ids[0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_scene::{Document, Scene};

    #[test]
    fn elements_have_their_names_and_all_they_need() {
        for element in Element::ALL {
            let name = element.name().replace(' ', "_").to_lowercase();
            assert_eq!(Element::parse(&name), Some(element));
        }
        assert_eq!(Element::parse("knob"), None);
        let node = Node {
            id: 1,
            name: "Canvas".into(),
            parent: None,
            transform: Transform::default(),
            asset: None,
        };
        let scene = Scene::new(Document {
            version: 1,
            nodes: vec![node],
        })
        .unwrap();
        let mut project =
            Project::from_scene(std::path::Path::new("."), &scene, None, None).unwrap();
        project.ui.canvases.insert(1, Default::default());
        for element in Element::ALL {
            let id = add(&mut project, element, 1).unwrap();
            let ids: Vec<u32> = (id..=project.high_id).collect();
            project.ui.validate(|id| id <= project.high_id).unwrap();
            // What it names is there, and is its own.
            let ui = &project.ui;
            let mut named = Vec::new();
            for (id, slider) in &ui.sliders {
                named.extend([(*id, slider.fill_rect), (*id, slider.handle_rect)]);
            }
            for (id, own) in &ui.scrollbars {
                named.push((*id, own.handle_rect));
            }
            for (id, own) in &ui.scroll_rects {
                named.extend(
                    [own.content, own.viewport, own.vertical_scrollbar].map(|to| (*id, to)),
                );
            }
            for (id, own) in &ui.dropdowns {
                named.push((*id, own.caption_text));
            }
            for (id, own) in &ui.input_fields {
                named.extend([(*id, own.text_component), (*id, own.placeholder)]);
            }
            for (id, own) in &ui.toggles {
                named.extend([(*id, own.graphic), (*id, own.selectable.target_graphic)]);
            }
            for (from, to) in named.into_iter().filter(|(from, _)| ids.contains(from)) {
                let to = to.unwrap_or_else(|| panic!("{element:?}: {from} lacks a part"));
                assert!(ids.contains(&to), "{element:?}");
            }
        }
        project.validated_scene().unwrap();
        // Each is seen on the screen.
        let layout = project.ui_layout_in(std::path::Path::new("."), [800.0, 600.0]);
        for id in 2..=project.high_id {
            let [w, h] = layout.rects[&id].size;
            // A slider at its beginning has filled nothing.
            let empty = project.ui.sliders.keys().any(|own| *own + 3 == id);
            assert!((w > 0.0 || empty) && h > 0.0, "{id}: {w} {h}");
        }
    }
}
