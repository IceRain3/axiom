//! What keeps an interface cheap while nothing about it changes: components
//! that tell when they were changed, and the last layout with what it was
//! made from. Objects that are out of the game, like the sleeping instances
//! of prefabs, cost nothing here.
use crate::ui::{RectTransformSettings, UiComponents, UiLayout, UiNode};
use crate::ui_widgets::WidgetRuntime;
use axiom_runtime::IdMap;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
    /// Another number only when objects may have other places now.
    layout: u64,
    /// Objects that were changed one by one.
    touched: Log,
    /// The same of those that have another place.
    placed: Log,
    /// Another number when anything may be another.
    whole: u64,
}

/// The last changes of single objects with the number after each, and the
/// number from which on all are known.
#[derive(Debug, Default)]
pub(crate) struct Log {
    known: u64,
    nodes: VecDeque<(u64, u32)>,
}

impl Log {
    /// Nothing is known of what was before this number.
    fn begin(&mut self, number: u64) {
        self.known = number;
        self.nodes.clear();
    }

    fn add(&mut self, number: u64, node: u32) {
        if self.nodes.len() >= TOUCHED {
            if let Some((number, _)) = self.nodes.pop_front() {
                self.known = number;
            }
        }
        self.nodes.push_back((number, node));
    }

    fn since(&self, number: u64) -> Option<BTreeSet<u32>> {
        (number >= self.known).then(|| {
            let later = self.nodes.iter().rev();
            let later = later.take_while(|(own, _)| *own > number);
            later.map(|(_, node)| *node).collect()
        })
    }
}

/// Most changes that are remembered one by one.
const TOUCHED: usize = 4096;

impl Default for Tracked {
    fn default() -> Self {
        UiComponents::default().into()
    }
}

impl From<UiComponents> for Tracked {
    fn from(components: UiComponents) -> Self {
        let mut tracked = Self {
            components,
            version: 0,
            layout: 0,
            touched: Log::default(),
            placed: Log::default(),
            whole: 0,
        };
        // Nobody knows what is in it.
        let _ = tracked.deref_mut();
        tracked
    }
}

impl Tracked {
    /// For changes of how an element looks and what it shows, which move
    /// nothing. Texts and pictures that places depend on are watched by
    /// themselves.
    pub fn look_mut(&mut self, node: u32) -> &mut UiComponents {
        self.version = fresh();
        self.touched.add(self.version, node);
        &mut self.components
    }

    /// For changes of one element that may move others.
    pub fn place_mut(&mut self, node: u32) -> &mut UiComponents {
        self.layout = fresh();
        self.placed.add(self.layout, node);
        self.look_mut(node)
    }

    /// The elements that were changed after a version; None: nobody knows.
    pub fn touched(&self, since: u64) -> Option<BTreeSet<u32>> {
        self.touched.since(since)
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
        (self.version, self.layout) = (fresh(), fresh());
        self.whole = self.version;
        self.touched.begin(self.version);
        self.placed.begin(self.layout);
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
    /// The version of the components that may all be others.
    version: u64,
    /// The version of the components' places.
    placed: u64,
    children: IdMap<Vec<u32>>,
    /// What moved at each layout.
    moved: Log,
    /// What told that the objects are the same.
    family: [u64; 2],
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

    /// Whether the objects have to be looked up again.
    pub fn outdated(&self, components: &Tracked, family: [u64; 2]) -> bool {
        self.version != components.whole || self.family != family
    }

    /// Take over the objects there are now.
    pub fn see(&mut self, components: &Tracked, family: [u64; 2], nodes: Vec<UiNode>) {
        self.family = family;
        if self.version != components.whole || self.nodes != nodes {
            self.version = components.whole;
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

    /// The objects that may have other places than at this layout.
    pub fn moved(&self, since: u64) -> Option<BTreeSet<u32>> {
        self.moved.since(since)
    }

    /// Change the layout when something it depends on changed. True: it is
    /// another one.
    pub fn lay_out(
        &mut self,
        components: &Tracked,
        widgets: &WidgetRuntime,
        screen: [f32; 2],
        layout: &mut UiLayout,
    ) -> bool {
        let places = widgets.places(components, &self.controls);
        let hidden = widgets.hidden_of(components, &self.controls.toggles);
        let same = self.layout != 0 && self.screen == screen && self.hidden == hidden;
        let same = same && !self.contents_changed(components, widgets);
        if same && self.places == places && self.placed == components.layout {
            return false;
        }
        // Single objects that moved, if there are not too many.
        let moved = components.placed.since(self.placed).filter(|_| same);
        let moved = moved.map(|mut moved| {
            let (old, new) = (&self.places, &places);
            for (one, other) in [(old, new), (new, old)] {
                let changed = one
                    .iter()
                    .filter(|(node, own)| other.get(node) != Some(own));
                moved.extend(changed.map(|(node, _)| *node));
            }
            moved
        });
        (self.places, self.hidden, self.screen) = (places, hidden, screen);
        self.placed = components.layout;
        let again = moved.filter(|moved| moved.len() * 4 < self.nodes.len().max(64));
        let again = again.and_then(|moved| self.again(components, widgets, layout, moved));
        let number = fresh();
        match again {
            Some(moved) => moved
                .into_iter()
                .for_each(|node| self.moved.add(number, node)),
            None => {
                let nodes: Vec<UiNode> = self
                    .nodes
                    .iter()
                    .map(|node| UiNode {
                        alive: node.alive && !self.hidden.contains(&node.node),
                        ..*node
                    })
                    .collect();
                self.children = crate::ui::children_of(&nodes);
                *layout = self.with_sizes(components, widgets, true, |places, sizes| {
                    crate::ui::layout_placed(components, &nodes, screen, places, sizes)
                });
                self.moved.begin(number);
            }
        }
        self.layout = number;
        self.count += 1;
        true
    }

    /// Lay out what is in the objects that moved. None: others move as well.
    /// Returns all objects that were laid out.
    fn again(
        &mut self,
        components: &UiComponents,
        widgets: &WidgetRuntime,
        layout: &mut UiLayout,
        moved: BTreeSet<u32>,
    ) -> Option<Vec<u32>> {
        let children = std::mem::take(&mut self.children);
        let screen = self.screen;
        let rects = self.with_sizes(components, widgets, false, |places, sizes| {
            let tree = crate::ui::Tree {
                components,
                children: &children,
                places,
                sizes,
                screen,
            };
            // Each by itself: one that is in another comes after it.
            let mut nodes: Vec<(u32, u32)> = (moved.into_iter())
                .filter_map(|node| Some((layout.rects.get(&node)?.depth, node)))
                .collect();
            nodes.sort_unstable();
            let mut out = Vec::new();
            for (_, node) in nodes {
                for rect in tree.again(layout, node)? {
                    out.push(rect.node);
                    layout.rects.insert(rect.node, rect);
                }
            }
            Some(out)
        });
        self.children = children;
        rects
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

    /// Work with the sizes of texts and pictures; `anew`: all of those that
    /// matter are asked for.
    fn with_sizes<T>(
        &mut self,
        components: &UiComponents,
        widgets: &WidgetRuntime,
        anew: bool,
        work: impl FnOnce(&BTreeMap<u32, RectTransformSettings>, &dyn crate::ui::Sizes) -> T,
    ) -> T {
        let Some(book) = &self.book else {
            return work(&self.places, &crate::ui::NoSizes);
        };
        let mut measured = std::mem::take(&mut self.measured);
        if anew {
            measured.begin();
        }
        let measured = std::cell::RefCell::new(measured);
        let contents = crate::ui_text::Contents {
            book,
            components,
            said: widgets.said(components),
            measured: &measured,
            wait: self.count == 0,
        };
        let done = work(&self.places, &contents);
        self.fonts = book.stamp();
        self.measured = measured.into_inner();
        done
    }
}

#[cfg(not(feature = "render"))]
impl UiState {
    fn contents_changed(&self, _: &UiComponents, _: &WidgetRuntime) -> bool {
        false
    }

    fn with_sizes<T>(
        &mut self,
        _: &UiComponents,
        _: &WidgetRuntime,
        _: bool,
        work: impl FnOnce(&BTreeMap<u32, RectTransformSettings>, &dyn crate::ui::Sizes) -> T,
    ) -> T {
        work(&self.places, &crate::ui::NoSizes)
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

    fn state_stamp(components: &Tracked) -> u64 {
        components.version
    }

    #[test]
    fn nothing_is_laid_out_twice() {
        let (components, nodes) = window(1);
        let mut widgets = WidgetRuntime::new(&components);
        let mut components = Tracked::from(components);
        let mut state = UiState::default();
        let mut layout = UiLayout::default();
        let screen = [800.0, 600.0];
        let mut lay_out =
            |components: &Tracked, widgets: &WidgetRuntime, nodes: &[UiNode], screen| {
                state.see(components, [0; 2], nodes.to_vec());
                let anew = state.lay_out(components, widgets, screen, &mut layout);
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
        // Another colour is another picture at the same places.
        let before = state_stamp(&components);
        components.look_mut(9).toggles.clear();
        assert_eq!(components.touched(before), Some([9].into()));
        assert_eq!(
            components.touched(state_stamp(&components)),
            Some([].into())
        );
        assert_ne!(state_stamp(&components), before);
        assert!(!lay_out(&components, &widgets, &nodes, [640.0, 480.0]).0);
        components.rect_transforms.remove(&2);
        assert_eq!(components.touched(before), None);
        assert!(lay_out(&components, &widgets, &nodes, [640.0, 480.0]).0);
        assert!(lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).0);
        assert!(!lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).0);
        assert_ne!(
            lay_out(&components, &widgets, &nodes[..11], [640.0, 480.0]).1,
            stamp
        );
    }

    /// Moving a few objects gives what laying out everything gives.
    #[test]
    fn single_objects_move_as_with_the_whole() {
        let (mut components, mut nodes) = window(1);
        let (row, more) = window(100);
        for id in 100..112 {
            components.copy_object(&row, id, id);
        }
        // The second one is in the first, in a row, and turned.
        components.canvases.remove(&100);
        components.horizontal_groups.insert(103, Default::default());
        nodes.extend(more);
        nodes[12].parent = Some(6);
        nodes[14].parent = Some(103);
        for _ in 0..80 {
            let node = nodes.len() as u32 + 200;
            nodes.push(UiNode {
                node,
                parent: Some(1),
                alive: true,
            });
        }
        let mut widgets = WidgetRuntime::new(&components);
        let mut components = Tracked::from(components);
        let (mut state, mut layout) = (UiState::default(), UiLayout::default());
        let screen = [800.0, 600.0];
        let mut laid = |components: &Tracked, widgets: &WidgetRuntime| {
            if state.outdated(components, [1, 1]) {
                state.see(components, [1, 1], nodes.clone());
            }
            let before = state.stamp(components)[1];
            let anew = state.lay_out(components, widgets, screen, &mut layout);
            let (mut fresh, mut whole) = (UiState::default(), UiLayout::default());
            fresh.see(components, [0; 2], nodes.clone());
            fresh.lay_out(components, widgets, screen, &mut whole);
            assert!(layout == whole);
            (anew, state.moved(before).map(|moved| moved.len()))
        };
        assert_eq!(laid(&components, &widgets), (true, None));
        assert_eq!(laid(&components, &widgets), (false, Some(0)));
        // The one that holds the others, a deep one, one in the row, which
        // moves the row, and a slider.
        let turn = |node: u32, angle: f32, components: &mut Tracked| {
            let rects = &mut components.place_mut(node).rect_transforms;
            let rect = rects.get_mut(&node).unwrap();
            (rect.rotation, rect.scale) = (angle, [0.5, 2.0]);
        };
        turn(5, 30.0, &mut components);
        let (_, moved) = laid(&components, &widgets);
        assert!(
            moved.is_some_and(|moved| (12..20).contains(&moved)),
            "{moved:?}"
        );
        turn(109, 10.0, &mut components);
        turn(5, 20.0, &mut components);
        assert!(laid(&components, &widgets).1.is_some());
        turn(102, 10.0, &mut components);
        assert_eq!(laid(&components, &widgets), (true, None));
        use crate::ui_widgets::WidgetValue::Number;
        widgets.set_value(&components, 2, &Number(0.9));
        assert_eq!(laid(&components, &widgets), (true, Some(2)));
        components
            .place_mut(300)
            .rect_transforms
            .insert(300, Default::default());
        assert!(laid(&components, &widgets).0);
        // One that is not there.
        components
            .place_mut(999)
            .rect_transforms
            .insert(999, Default::default());
        assert_eq!(laid(&components, &widgets), (true, Some(0)));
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
        state.see(&components, [0; 2], nodes);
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
