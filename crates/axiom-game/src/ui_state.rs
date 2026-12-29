//! What keeps an interface cheap while nothing about it changes: components
//! that tell when they were changed, and the last layout with what it was
//! made from. Objects that are out of the game, like the sleeping instances
//! of prefabs, cost nothing here.
use crate::ui::{RectTransformSettings, UiComponents, UiLayout, UiNode};
use crate::ui_widgets::WidgetRuntime;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};

/// Another number for each state there ever was.
fn fresh() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Components that get another version whenever somebody may change them.
#[derive(Debug)]
pub(crate) struct Tracked {
    components: UiComponents,
    version: u64,
}

impl Default for Tracked {
    fn default() -> Self {
        UiComponents::default().into()
    }
}

impl From<UiComponents> for Tracked {
    fn from(components: UiComponents) -> Self {
        Self {
            components,
            version: fresh(),
        }
    }
}

impl Deref for Tracked {
    type Target = UiComponents;

    fn deref(&self) -> &UiComponents {
        &self.components
    }
}

impl DerefMut for Tracked {
    fn deref_mut(&mut self) -> &mut UiComponents {
        self.version = fresh();
        &mut self.components
    }
}

/// Controls among the objects that are in the game.
#[derive(Default)]
pub(crate) struct LiveControls {
    pub sliders: Vec<u32>,
    pub scrollbars: Vec<u32>,
    pub scroll_rects: Vec<u32>,
    pub toggles: Vec<u32>,
}

impl LiveControls {
    fn of(components: &UiComponents, nodes: &[UiNode]) -> Self {
        fn among<T>(map: &BTreeMap<u32, T>, nodes: &[UiNode]) -> Vec<u32> {
            if map.is_empty() {
                return Vec::new();
            }
            let nodes = nodes.iter().filter(|node| node.alive);
            let own = nodes.filter(|node| map.contains_key(&node.node));
            own.map(|node| node.node).collect()
        }
        Self {
            sliders: among(&components.sliders, nodes),
            scrollbars: among(&components.scrollbars, nodes),
            scroll_rects: among(&components.scroll_rects, nodes),
            toggles: among(&components.toggles, nodes),
        }
    }
}

/// The interface as it was laid out last.
#[derive(Default)]
pub(crate) struct UiState {
    /// The version of the components.
    version: u64,
    nodes: Vec<UiNode>,
    pub controls: LiveControls,
    /// Rectangles the controls place, and objects they hide.
    places: BTreeMap<u32, RectTransformSettings>,
    hidden: BTreeSet<u32>,
    screen: [f32; 2],
    layout: u64,
    /// Layouts worked out so far.
    pub count: u64,
    /// Fonts and pictures of the project, for the sizes of texts.
    #[cfg(feature = "render")]
    pub book: Option<std::sync::Arc<crate::ui_text::Book>>,
    #[cfg(feature = "render")]
    measured: crate::ui_text::Measured,
    /// The fonts there were at the last layout.
    #[cfg(feature = "render")]
    fonts: u64,
}

impl UiState {
    /// The version of the components and of the layout, for who draws them.
    pub fn stamp(&self, components: &Tracked) -> [u64; 2] {
        [components.version, self.layout]
    }

    /// Take over the objects of this tick.
    pub fn see(&mut self, components: &Tracked, nodes: Vec<UiNode>) {
        if self.version != components.version || self.nodes != nodes {
            self.version = components.version;
            self.take(components, nodes);
        }
    }

    /// Other objects, or components: laid out again, whatever the controls
    /// say.
    pub fn take(&mut self, components: &UiComponents, nodes: Vec<UiNode>) {
        self.controls = LiveControls::of(components, &nodes);
        self.nodes = nodes;
        self.layout = 0;
    }

    /// Another layout when something it depends on changed.
    pub fn lay_out(
        &mut self,
        components: &UiComponents,
        widgets: &WidgetRuntime,
        screen: [f32; 2],
    ) -> Option<UiLayout> {
        let places = widgets.places(components, &self.controls);
        let hidden = widgets.hidden_of(components, &self.controls.toggles);
        let same = self.layout != 0 && self.screen == screen;
        let same = same && self.places == places && self.hidden == hidden;
        if same && !self.contents_changed(components, widgets) {
            return None;
        }
        let nodes: Vec<UiNode> = self
            .nodes
            .iter()
            .map(|node| UiNode {
                alive: node.alive && !hidden.contains(&node.node),
                ..*node
            })
            .collect();
        let layout = self.place(components, widgets, &nodes, screen, &places);
        (self.places, self.hidden, self.screen) = (places, hidden, screen);
        self.layout = fresh();
        self.count += 1;
        Some(layout)
    }
}

#[cfg(feature = "render")]
impl UiState {
    /// Whether a text that has a say in the layout is another one, or its
    /// font came.
    fn contents_changed(&self, components: &UiComponents, widgets: &WidgetRuntime) -> bool {
        let Some(book) = &self.book else {
            return false;
        };
        let measured = &self.measured;
        measured.waits(components, book);
        book.stamp() != self.fonts && measured.any() || measured.changed(components, widgets)
    }

    fn place(
        &mut self,
        components: &UiComponents,
        widgets: &WidgetRuntime,
        nodes: &[UiNode],
        screen: [f32; 2],
        places: &BTreeMap<u32, RectTransformSettings>,
    ) -> UiLayout {
        let Some(book) = &self.book else {
            return crate::ui::layout_placed(
                components,
                nodes,
                screen,
                places,
                &crate::ui::NoSizes,
            );
        };
        let mut measured = std::mem::take(&mut self.measured);
        measured.begin();
        let measured = std::cell::RefCell::new(measured);
        let contents = crate::ui_text::Contents {
            book,
            components,
            widgets,
            measured: &measured,
            wait: self.count == 0,
        };
        let layout = crate::ui::layout_placed(components, nodes, screen, places, &contents);
        self.fonts = book.stamp();
        self.measured = measured.into_inner();
        layout
    }
}

#[cfg(not(feature = "render"))]
impl UiState {
    fn contents_changed(&self, _: &UiComponents, _: &WidgetRuntime) -> bool {
        false
    }

    fn place(
        &mut self,
        components: &UiComponents,
        _: &WidgetRuntime,
        nodes: &[UiNode],
        screen: [f32; 2],
        places: &BTreeMap<u32, RectTransformSettings>,
    ) -> UiLayout {
        crate::ui::layout_placed(components, nodes, screen, places, &crate::ui::NoSizes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A canvas with a slider, a scrollbar, a list and a toggle, from `first`
    /// on, with rectangles of their own.
    fn window(first: u32) -> (UiComponents, Vec<UiNode>) {
        let id = |at: u32| first + at;
        let rect = json!({"anchor_min": [0.2, 0.1], "anchor_max": [0.8, 0.9],
            "anchored_position": [3.0, 4.0], "size_delta": [30.0, 40.0]});
        let rects: serde_json::Map<String, serde_json::Value> = (1..12)
            .map(|at| (id(at).to_string(), rect.clone()))
            .collect();
        let one = |at: u32, value: serde_json::Value| json!({ id(at).to_string(): value });
        let components = serde_json::from_value(json!({
            "canvases": one(0, json!({})),
            "rect_transforms": rects,
            "sliders": one(1, json!({"fill_rect": id(2), "handle_rect": id(3), "value": 0.3})),
            "scrollbars": one(4, json!({"handle_rect": id(5), "size": 0.25, "value": 0.5})),
            "scroll_rects": one(6, json!({"content": id(7), "vertical_scrollbar": id(4)})),
            "toggles": one(8, json!({"graphic": id(9), "is_on": false})),
        }));
        let parents = [0, 0, 1, 1, 0, 4, 0, 6, 0, 8, 9, 7];
        let nodes = parents.iter().enumerate().map(|(at, parent)| UiNode {
            node: id(at as u32),
            parent: (at > 0).then(|| id(*parent)),
            alive: true,
        });
        (components.unwrap(), nodes.collect())
    }

    /// What controls place is where a copy of all components has it.
    #[test]
    fn controls_place_the_same_as_with_a_copy() {
        let (components, nodes) = window(1);
        let mut widgets = WidgetRuntime::new(&components);
        for (value, offset) in [(0.0, 0.0), (0.7, 25.0), (1.0, -10.0)] {
            use crate::ui_widgets::WidgetValue::Number;
            widgets.set_value(&components, 2, &Number(value));
            widgets.set_value(&components, 5, &Number(1.0 - value));
            widgets.scrolls.insert(7, [offset, offset * 2.0]);
            let copy = widgets.drive(&components);
            let shown: Vec<UiNode> = nodes
                .iter()
                .map(|node| UiNode {
                    alive: node.node != 10,
                    ..*node
                })
                .collect();
            let wanted = crate::ui::layout(&copy, &shown, [800.0, 600.0]);
            let layout = widgets.layout(&components, nodes.clone(), [800.0, 600.0]);
            assert_eq!(layout, wanted, "{value}");
            assert!(!layout.rects.contains_key(&10), "a toggle that is off");
            assert_eq!(layout.rects.len(), 10);
        }
    }

    #[test]
    fn nothing_is_laid_out_twice() {
        let (components, nodes) = window(1);
        let mut widgets = WidgetRuntime::new(&components);
        let mut components = Tracked::from(components);
        let mut state = UiState::default();
        let screen = [800.0, 600.0];
        let mut lay_out =
            |components: &Tracked, widgets: &WidgetRuntime, nodes: &[UiNode], screen| {
                state.see(components, nodes.to_vec());
                let anew = state.lay_out(components, widgets, screen).is_some();
                (anew, state.stamp(components))
            };
        let (anew, stamp) = lay_out(&components, &widgets, &nodes, screen);
        assert!(anew);
        assert_eq!(
            lay_out(&components, &widgets, &nodes, screen),
            (false, stamp)
        );
        // A control, the screen, a component, an object that goes.
        use crate::ui_widgets::WidgetValue::{Flag, Number};
        widgets.set_value(&components, 2, &Number(0.9));
        assert!(lay_out(&components, &widgets, &nodes, screen).0);
        widgets.set_value(&components, 9, &Flag(true));
        assert!(lay_out(&components, &widgets, &nodes, screen).0);
        assert!(lay_out(&components, &widgets, &nodes, [640.0, 480.0]).0);
        components.rect_transforms.remove(&2);
        assert!(lay_out(&components, &widgets, &nodes, [640.0, 480.0]).0);
        assert!(lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).0);
        assert!(!lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).0);
        assert_ne!(
            lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).1,
            stamp
        );
    }

    /// Controls of objects that are not in the game are not gone through.
    #[test]
    fn sleeping_controls_are_left_out() {
        let (mut components, nodes) = window(1);
        for copy in 1..50 {
            let (more, _) = window(copy * 100);
            for id in copy * 100..copy * 100 + 12 {
                components.copy_object(&more, id, id);
            }
        }
        let widgets = WidgetRuntime::new(&components);
        let components = Tracked::from(components);
        assert_eq!(components.sliders.len(), 50);
        let mut state = UiState::default();
        state.see(&components, nodes);
        let controls = &state.controls;
        let all = [
            &controls.sliders,
            &controls.scrollbars,
            &controls.scroll_rects,
            &controls.toggles,
        ];
        assert_eq!(all.map(|own| own.len()), [1; 4]);
        assert_eq!(widgets.places(&components, controls).len(), 3);
        // One element alone is taken without going through the others.
        let alone = components.only(101);
        assert_eq!((alone.sliders.len(), alone.rect_transforms.len()), (1, 1));
        assert_eq!(alone, components.rekey(|id| (id == 101).then_some(id)));
    }
}
