//! Unity's event system for scene objects: an **Event System** with a
//! **Standalone Input Module** turns the pointer (mouse) and navigation
//! actions into events; **Physics Raycasters** (on cameras) find colliders
//! under the pointer and **Graphic Raycasters** find the visible objects
//! of their hierarchy; objects receive the events in script hooks
//! (`fn on_pointer_click(ctx, event)`, …) and through **Event Trigger**
//! entries. Settings are authored data; [`EventRuntime`] runs inside the
//! fixed game step without JSON.
use axiom_core::{Error, Result};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Entries of one Event Trigger.
pub const MAX_TRIGGER_ENTRIES: usize = 32;
/// Event Triggers per scene.
pub const MAX_TRIGGERS: usize = 1024;
/// Events dispatched in one fixed step.
pub const MAX_EVENTS_PER_STEP: usize = 64;

/// What happened to an object (Unity's EventTriggerType).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    PointerEnter,
    PointerExit,
    PointerDown,
    PointerUp,
    PointerClick,
    InitializePotentialDrag,
    BeginDrag,
    Drag,
    EndDrag,
    Drop,
    Scroll,
    UpdateSelected,
    Select,
    Deselect,
    Move,
    Submit,
    Cancel,
}

impl EventKind {
    pub const ALL: [EventKind; 17] = [
        EventKind::PointerEnter,
        EventKind::PointerExit,
        EventKind::PointerDown,
        EventKind::PointerUp,
        EventKind::PointerClick,
        EventKind::InitializePotentialDrag,
        EventKind::BeginDrag,
        EventKind::Drag,
        EventKind::EndDrag,
        EventKind::Drop,
        EventKind::Scroll,
        EventKind::UpdateSelected,
        EventKind::Select,
        EventKind::Deselect,
        EventKind::Move,
        EventKind::Submit,
        EventKind::Cancel,
    ];

    /// `pointer_click`.
    pub fn name(self) -> &'static str {
        match self {
            EventKind::PointerEnter => "pointer_enter",
            EventKind::PointerExit => "pointer_exit",
            EventKind::PointerDown => "pointer_down",
            EventKind::PointerUp => "pointer_up",
            EventKind::PointerClick => "pointer_click",
            EventKind::InitializePotentialDrag => "initialize_potential_drag",
            EventKind::BeginDrag => "begin_drag",
            EventKind::Drag => "drag",
            EventKind::EndDrag => "end_drag",
            EventKind::Drop => "drop",
            EventKind::Scroll => "scroll",
            EventKind::UpdateSelected => "update_selected",
            EventKind::Select => "select",
            EventKind::Deselect => "deselect",
            EventKind::Move => "move",
            EventKind::Submit => "submit",
            EventKind::Cancel => "cancel",
        }
    }

    /// The script hook: `on_pointer_click(ctx, event)`.
    pub fn hook(self) -> &'static str {
        match self {
            EventKind::PointerEnter => "on_pointer_enter",
            EventKind::PointerExit => "on_pointer_exit",
            EventKind::PointerDown => "on_pointer_down",
            EventKind::PointerUp => "on_pointer_up",
            EventKind::PointerClick => "on_pointer_click",
            EventKind::InitializePotentialDrag => "on_initialize_potential_drag",
            EventKind::BeginDrag => "on_begin_drag",
            EventKind::Drag => "on_drag",
            EventKind::EndDrag => "on_end_drag",
            EventKind::Drop => "on_drop",
            EventKind::Scroll => "on_scroll",
            EventKind::UpdateSelected => "on_update_selected",
            EventKind::Select => "on_select",
            EventKind::Deselect => "on_deselect",
            EventKind::Move => "on_move",
            EventKind::Submit => "on_submit",
            EventKind::Cancel => "on_cancel",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

fn check(ok: bool, what: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error(format!("invalid {what}")))
    }
}

/// The scene's Event System: one per scene.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventSystemSettings {
    /// Object selected when the game starts.
    pub first_selected: Option<u32>,
    /// Send move, submit and cancel to the selected object.
    pub send_navigation_events: bool,
    /// Pixels the pointer moves with a button down before a drag begins.
    pub drag_threshold: f32,
}

impl Default for EventSystemSettings {
    fn default() -> Self {
        Self {
            first_selected: None,
            send_navigation_events: true,
            drag_threshold: 10.0,
        }
    }
}

impl EventSystemSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.0..=1000.0).contains(&self.drag_threshold),
            "event system",
        )
    }
}

/// Mouse and navigation input of the Event System (Unity's Standalone
/// Input Module). Axis and button names are input actions of the project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InputModuleSettings {
    /// Left/right navigation (positive: right).
    pub horizontal: String,
    /// Up/down navigation (negative: up, like `move_z` with W).
    pub vertical: String,
    pub submit: String,
    pub cancel: String,
    /// Repeated moves per second while a direction is held.
    pub actions_per_second: f32,
    /// Seconds before a held direction starts repeating.
    pub repeat_delay: f32,
}

impl Default for InputModuleSettings {
    fn default() -> Self {
        Self {
            horizontal: "move_x".into(),
            vertical: "move_z".into(),
            submit: "jump".into(),
            cancel: String::new(),
            actions_per_second: 10.0,
            repeat_delay: 0.5,
        }
    }
}

fn action_name_ok(name: &str) -> bool {
    name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl InputModuleSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            [&self.horizontal, &self.vertical, &self.submit, &self.cancel]
                .iter()
                .all(|name| action_name_ok(name))
                && (0.1..=100.0).contains(&self.actions_per_second)
                && (0.0..=10.0).contains(&self.repeat_delay),
            "standalone input module",
        )
    }
}

/// Finds colliders under the pointer through its object's camera.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PhysicsRaycasterSettings {
    /// Collision layers that receive events.
    pub event_mask: u32,
    /// Farthest hit, metres.
    pub max_distance: f32,
}

impl Default for PhysicsRaycasterSettings {
    fn default() -> Self {
        Self {
            event_mask: u32::MAX,
            max_distance: 1000.0,
        }
    }
}

impl PhysicsRaycasterSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            (0.01..=100_000.0).contains(&self.max_distance),
            "physics raycaster",
        )
    }
}

/// What may hide a graphic from the pointer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocking {
    #[default]
    None,
    /// Colliders in front of the graphic.
    ThreeD,
}

/// Finds the visible objects (their mesh boxes) of its object's hierarchy
/// under the pointer, through the camera showing the game. The scene has
/// no UI canvas yet: the hierarchy plays the canvas's part.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GraphicRaycasterSettings {
    /// Skip objects whose +Z axis faces the camera (Unity's Ignore Reversed
    /// Graphics; a UI element faces away from the camera along +Z).
    pub ignore_reversed: bool,
    pub blocking: Blocking,
    pub blocking_mask: u32,
}

impl Default for GraphicRaycasterSettings {
    fn default() -> Self {
        Self {
            ignore_reversed: false,
            blocking: Blocking::None,
            blocking_mask: u32::MAX,
        }
    }
}

/// What an Event Trigger entry does.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerAction {
    /// Call the target's script function `argument(ctx, event)`.
    #[default]
    Call,
    PlaySound,
    StopSound,
    PlayParticles,
    StopParticles,
    /// Play the Animator clip `argument`.
    PlayAnimation,
    Destroy,
    /// Make the target the selected object.
    Select,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TriggerEntry {
    pub event: EventKind,
    /// The object acted on (`None`: the trigger's own object).
    pub target: Option<u32>,
    pub action: TriggerAction,
    /// Function or clip name.
    pub argument: String,
}

impl Default for TriggerEntry {
    fn default() -> Self {
        Self {
            event: EventKind::PointerClick,
            target: None,
            action: TriggerAction::Call,
            argument: "on_click".into(),
        }
    }
}

/// Events of its object and what each one does (Unity's Event Trigger).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventTriggerSettings {
    pub entries: Vec<TriggerEntry>,
}

impl EventTriggerSettings {
    pub fn validate(&self) -> Result<()> {
        check(
            self.entries.len() <= MAX_TRIGGER_ENTRIES
                && self.entries.iter().all(|entry| {
                    entry.argument.len() <= 128
                        && match entry.action {
                            TriggerAction::Call => {
                                !entry.argument.is_empty()
                                    && entry
                                        .argument
                                        .chars()
                                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                                    && !entry.argument.starts_with(|c: char| c.is_ascii_digit())
                            }
                            TriggerAction::PlayAnimation => !entry.argument.is_empty(),
                            _ => true,
                        }
                }),
            "event trigger",
        )
    }

    pub fn handles(&self, kind: EventKind) -> bool {
        self.entries.iter().any(|entry| entry.event == kind)
    }
}

/// The kinds of event component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum EventComponentKind {
    EventSystem,
    InputModule,
    PhysicsRaycaster,
    GraphicRaycaster,
    Trigger,
}

impl EventComponentKind {
    pub const ALL: [EventComponentKind; 5] = [
        EventComponentKind::EventSystem,
        EventComponentKind::InputModule,
        EventComponentKind::PhysicsRaycaster,
        EventComponentKind::GraphicRaycaster,
        EventComponentKind::Trigger,
    ];

    pub fn name(self) -> &'static str {
        match self {
            EventComponentKind::EventSystem => "event_system",
            EventComponentKind::InputModule => "standalone_input_module",
            EventComponentKind::PhysicsRaycaster => "physics_raycaster",
            EventComponentKind::GraphicRaycaster => "graphic_raycaster",
            EventComponentKind::Trigger => "event_trigger",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            EventComponentKind::EventSystem => "Event System",
            EventComponentKind::InputModule => "Standalone Input Module",
            EventComponentKind::PhysicsRaycaster => "Physics Raycaster",
            EventComponentKind::GraphicRaycaster => "Graphic Raycaster",
            EventComponentKind::Trigger => "Event Trigger",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Event components by object id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub event_systems: BTreeMap<u32, EventSystemSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub input_modules: BTreeMap<u32, InputModuleSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub physics_raycasters: BTreeMap<u32, PhysicsRaycasterSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub graphic_raycasters: BTreeMap<u32, GraphicRaycasterSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub triggers: BTreeMap<u32, EventTriggerSettings>,
}

macro_rules! for_each_map {
    ($self:ident, $map:ident => $body:expr) => {{
        {
            let $map = &mut $self.event_systems;
            $body
        }
        {
            let $map = &mut $self.input_modules;
            $body
        }
        {
            let $map = &mut $self.physics_raycasters;
            $body
        }
        {
            let $map = &mut $self.graphic_raycasters;
            $body
        }
        {
            let $map = &mut $self.triggers;
            $body
        }
    }};
}

impl EventComponents {
    pub fn is_empty(&self) -> bool {
        self.event_systems.is_empty()
            && self.input_modules.is_empty()
            && self.physics_raycasters.is_empty()
            && self.graphic_raycasters.is_empty()
            && self.triggers.is_empty()
    }

    pub fn objects(&self) -> BTreeSet<u32> {
        self.event_systems
            .keys()
            .chain(self.input_modules.keys())
            .chain(self.physics_raycasters.keys())
            .chain(self.graphic_raycasters.keys())
            .chain(self.triggers.keys())
            .copied()
            .collect()
    }

    pub fn has(&self, id: u32, kind: EventComponentKind) -> bool {
        match kind {
            EventComponentKind::EventSystem => self.event_systems.contains_key(&id),
            EventComponentKind::InputModule => self.input_modules.contains_key(&id),
            EventComponentKind::PhysicsRaycaster => self.physics_raycasters.contains_key(&id),
            EventComponentKind::GraphicRaycaster => self.graphic_raycasters.contains_key(&id),
            EventComponentKind::Trigger => self.triggers.contains_key(&id),
        }
    }

    pub fn kinds(&self, id: u32) -> Vec<EventComponentKind> {
        EventComponentKind::ALL
            .into_iter()
            .filter(|&kind| self.has(id, kind))
            .collect()
    }

    /// The object with the Event System.
    pub fn event_system(&self) -> Option<u32> {
        self.event_systems.keys().next().copied()
    }

    /// A component's settings as JSON (authoring commands only).
    pub fn get(&self, id: u32, kind: EventComponentKind) -> Option<Value> {
        fn json<T: Serialize>(value: Option<&T>) -> Option<Value> {
            value.and_then(|value| serde_json::to_value(value).ok())
        }
        match kind {
            EventComponentKind::EventSystem => json(self.event_systems.get(&id)),
            EventComponentKind::InputModule => json(self.input_modules.get(&id)),
            EventComponentKind::PhysicsRaycaster => json(self.physics_raycasters.get(&id)),
            EventComponentKind::GraphicRaycaster => json(self.graphic_raycasters.get(&id)),
            EventComponentKind::Trigger => json(self.triggers.get(&id)),
        }
    }

    /// Add or replace a component from JSON (`Some(None)`: the defaults),
    /// or remove it (`None`). Rules across components are checked by
    /// [`Self::validate`].
    pub fn set(
        &mut self,
        id: u32,
        kind: EventComponentKind,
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
        let Some(value) = settings else {
            let removed = match kind {
                EventComponentKind::EventSystem => self.event_systems.remove(&id).is_some(),
                EventComponentKind::InputModule => self.input_modules.remove(&id).is_some(),
                EventComponentKind::PhysicsRaycaster => {
                    self.physics_raycasters.remove(&id).is_some()
                }
                EventComponentKind::GraphicRaycaster => {
                    self.graphic_raycasters.remove(&id).is_some()
                }
                EventComponentKind::Trigger => self.triggers.remove(&id).is_some(),
            };
            return check(
                removed,
                &format!("removal: the object has no {}", kind.title()),
            );
        };
        match kind {
            EventComponentKind::EventSystem => {
                let settings: EventSystemSettings = parse(value)?;
                settings.validate()?;
                self.event_systems.insert(id, settings);
            }
            EventComponentKind::InputModule => {
                let settings: InputModuleSettings = parse(value)?;
                settings.validate()?;
                self.input_modules.insert(id, settings);
            }
            EventComponentKind::PhysicsRaycaster => {
                let settings: PhysicsRaycasterSettings = parse(value)?;
                settings.validate()?;
                self.physics_raycasters.insert(id, settings);
            }
            EventComponentKind::GraphicRaycaster => {
                let settings: GraphicRaycasterSettings = parse(value)?;
                self.graphic_raycasters.insert(id, settings);
            }
            EventComponentKind::Trigger => {
                let settings: EventTriggerSettings = parse(value)?;
                settings.validate()?;
                self.triggers.insert(id, settings);
            }
        }
        Ok(())
    }

    pub fn remove_object(&mut self, id: u32) {
        for_each_map!(self, map => { map.remove(&id); });
    }

    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        for_each_map!(self, map => map.retain(|id, _| keep(*id)));
        // References to removed objects are dropped too.
        for system in self.event_systems.values_mut() {
            if system.first_selected.is_some_and(|id| !keep(id)) {
                system.first_selected = None;
            }
        }
        for trigger in self.triggers.values_mut() {
            trigger
                .entries
                .retain(|entry| entry.target.is_none_or(&keep));
        }
    }

    /// The components of `from`'s object `source` copied onto `to`. A
    /// scene keeps one Event System, so `skip_event_system` leaves it (and
    /// its input module) out.
    pub fn copy_object(&mut self, from: &EventComponents, source: u32, to: u32) {
        if self.event_systems.is_empty() {
            if let Some(settings) = from.event_systems.get(&source) {
                self.event_systems.insert(to, *settings);
            }
            if let Some(settings) = from.input_modules.get(&source) {
                self.input_modules.insert(to, settings.clone());
            }
        }
        if let Some(settings) = from.physics_raycasters.get(&source) {
            self.physics_raycasters.insert(to, *settings);
        }
        if let Some(settings) = from.graphic_raycasters.get(&source) {
            self.graphic_raycasters.insert(to, *settings);
        }
        if let Some(settings) = from.triggers.get(&source) {
            self.triggers.insert(to, settings.clone());
        }
    }

    /// Re-key every component and object reference through `map`; entries
    /// whose id is not mapped are dropped, references to unmapped objects
    /// are kept as they are.
    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> EventComponents {
        let reference = |id: u32| map(id).unwrap_or(id);
        macro_rules! rekey {
            ($field:ident) => {
                self.$field
                    .iter()
                    .filter_map(|(id, settings)| map(*id).map(|id| (id, settings.clone())))
                    .collect()
            };
        }
        let mut result = EventComponents {
            event_systems: rekey!(event_systems),
            input_modules: rekey!(input_modules),
            physics_raycasters: rekey!(physics_raycasters),
            graphic_raycasters: rekey!(graphic_raycasters),
            triggers: rekey!(triggers),
        };
        for system in result.event_systems.values_mut() {
            system.first_selected = system.first_selected.map(reference);
        }
        for trigger in result.triggers.values_mut() {
            for entry in &mut trigger.entries {
                entry.target = entry.target.map(reference);
            }
        }
        result
    }

    /// Limits and cross-component rules: one Event System, input modules
    /// only beside it, Physics Raycasters on cameras (`camera` says whether
    /// an object has one), references to existing objects (`known`).
    pub fn validate(
        &self,
        known: impl Fn(u32) -> bool,
        camera: impl Fn(u32) -> bool,
    ) -> Result<()> {
        if self.event_systems.len() > 1 {
            return Err(Error("a scene has one Event System".into()));
        }
        if self
            .input_modules
            .keys()
            .any(|id| !self.event_systems.contains_key(id))
        {
            return Err(Error(
                "a Standalone Input Module needs the Event System on its object".into(),
            ));
        }
        let count = crate::limits::of_the_scene(self.triggers.keys());
        if count > MAX_TRIGGERS {
            return Err(Error(format!(
                "a scene can have at most {MAX_TRIGGERS} Event Triggers, this one has {count}; buttons and scripts need none"
            )));
        }
        if self.physics_raycasters.keys().any(|&id| !camera(id)) {
            return Err(Error(
                "a Physics Raycaster needs a Camera on its object".into(),
            ));
        }
        if self.objects().into_iter().any(|id| !known(id)) {
            return Err(Error("event component on an unknown object".into()));
        }
        for system in self.event_systems.values() {
            system.validate()?;
            if system.first_selected.is_some_and(|id| !known(id)) {
                return Err(Error("First Selected is an unknown object".into()));
            }
        }
        self.input_modules
            .values()
            .try_for_each(InputModuleSettings::validate)?;
        self.physics_raycasters
            .values()
            .try_for_each(PhysicsRaycasterSettings::validate)?;
        for trigger in self.triggers.values() {
            trigger.validate()?;
            if trigger
                .entries
                .iter()
                .any(|entry| entry.target.is_some_and(|id| !known(id)))
            {
                return Err(Error("Event Trigger target is an unknown object".into()));
            }
        }
        Ok(())
    }
}

/// How a camera sees: its field of view in degrees, and half of the height it
/// sees when it is orthographic.
pub type Lens = (f32, Option<f32>);

/// The camera a game view is drawn with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewCamera {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub fov_degrees: f32,
    /// What is up in the picture, about.
    pub up: [f32; 3],
    /// Everything in its size, so many metres up from the middle.
    pub orthographic: Option<f32>,
}

impl ViewCamera {
    /// Forward, right and up of the picture.
    fn axes(&self) -> [Vec3; 3] {
        let away = Vec3::from_array(self.target) - Vec3::from_array(self.eye);
        let forward = away.normalize_or_zero();
        let right = forward.cross(Vec3::from_array(self.up)).normalize_or_zero();
        [forward, right, right.cross(forward)]
    }
}

/// The pointer over a game view, given by the host every frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointerInput {
    /// Pixels from the view's top-left corner.
    pub position: [f32; 2],
    /// View size in pixels.
    pub size: [f32; 2],
    /// Whether the pointer is over the view.
    pub inside: bool,
    /// Left, right and middle buttons.
    pub buttons: [bool; 3],
    /// Buttons pressed and released since the last frame (a click can
    /// start and end between two frames).
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    /// Wheel lines this frame (positive: away from the user).
    pub scroll: f32,
    /// Mouse movement this frame in pixels when the host knows it apart
    /// from the position (a locked cursor); zero: from the position.
    pub motion: [f32; 2],
    /// The camera showing the game (Graphic Raycasters cast through it).
    pub camera: Option<ViewCamera>,
}

/// An event for an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EventData {
    pub kind: EventKind,
    /// Mouse button (0 left, 1 right, 2 middle) of pointer presses.
    pub button: u8,
    pub position: [f32; 2],
    pub delta: [f32; 2],
    pub scroll: f32,
    /// World point and distance of the hit under the pointer.
    pub point: Option<[f32; 3]>,
    pub distance: f32,
    /// The pressed object (clicks), the dragged one (drops).
    pub other: Option<u32>,
    /// Move direction: x right, y up (each -1, 0 or 1).
    pub direction: [i8; 2],
}

impl EventData {
    pub(crate) fn new(kind: EventKind) -> Self {
        Self {
            kind,
            button: 0,
            position: [0.0; 2],
            delta: [0.0; 2],
            scroll: 0.0,
            point: None,
            distance: 0.0,
            other: None,
            direction: [0; 2],
        }
    }
}

/// An event delivered to an object (after bubbling to the first object of
/// the hierarchy that handles it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dispatch {
    pub node: u32,
    pub data: EventData,
}

/// A scene object as the event system sees it.
#[derive(Clone, Copy)]
pub struct EventObject {
    pub node: u32,
    pub parent: Option<u32>,
    pub matrix: Mat4,
    /// Local box of its mesh, when it has one.
    pub bounds: Option<(Vec3, Vec3)>,
    pub alive: bool,
}

/// The scene as the Event System looks at it: a few objects of many, so it
/// asks for each instead of getting a list of all.
pub trait EventScene {
    fn parent(&self, node: u32) -> Option<u32>;
    /// Whether the object is in the game now.
    fn alive(&self, node: u32) -> bool;
    /// The object, if there is one.
    fn object(&self, node: u32) -> Option<EventObject>;
    /// The object and everything under it that is in the game.
    fn hierarchy(&self, root: u32) -> Vec<EventObject>;
}

impl EventScene for [EventObject] {
    fn parent(&self, node: u32) -> Option<u32> {
        self.object(node)?.parent
    }

    fn alive(&self, node: u32) -> bool {
        self.object(node).is_some_and(|object| object.alive)
    }

    fn object(&self, node: u32) -> Option<EventObject> {
        self.iter().find(|object| object.node == node).copied()
    }

    fn hierarchy(&self, root: u32) -> Vec<EventObject> {
        let under = |object: &&EventObject| {
            let mut current = Some(object.node);
            for _ in 0..=64 {
                match current {
                    Some(id) if id == root => return object.alive,
                    Some(id) => current = self.parent(id),
                    None => return false,
                }
            }
            false
        };
        self.iter().filter(under).copied().collect()
    }
}

#[derive(Debug, Clone, Copy)]
struct Press {
    /// Handler of pointer_down (or the hit object).
    target: u32,
    /// The object under the pointer when pressed (click/drag source).
    raw: u32,
    start: [f32; 2],
    dragging: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Hit {
    node: u32,
    distance: f32,
    point: Vec3,
}

/// Runtime state of the scene's event system.
#[derive(Debug, Clone)]
pub struct EventRuntime {
    components: EventComponents,
    cameras: BTreeMap<u32, Lens>,
    pointer: PointerInput,
    /// Press and release edges since the last step, per button.
    downs: [bool; 3],
    ups: [bool; 3],
    held: [bool; 3],
    scroll: f32,
    last_position: Option<[f32; 2]>,
    hovered: Vec<u32>,
    hit: Option<Hit>,
    presses: [Option<Press>; 3],
    selected: Option<u32>,
    select_request: Option<Option<u32>>,
    started: bool,
    nav_direction: [i8; 2],
    nav_next: f32,
    nav_repeats: u32,
    /// A move from the selected object that nothing on it took.
    free_move: Option<(u32, [i8; 2])>,
    time: f32,
    /// The UI object under the pointer (from the canvases' layout) and the
    /// canvases whose Graphic Raycaster hits UI instead of mesh boxes.
    ui_hit: Option<(u32, f32)>,
    ui_canvases: BTreeSet<u32>,
}

impl EventRuntime {
    /// `cameras`: field of view (degrees) of each object with a Camera.
    pub fn new(components: EventComponents, cameras: BTreeMap<u32, Lens>) -> Self {
        Self {
            components,
            cameras,
            pointer: PointerInput::default(),
            downs: [false; 3],
            ups: [false; 3],
            held: [false; 3],
            scroll: 0.0,
            last_position: None,
            hovered: Vec::new(),
            hit: None,
            presses: [None; 3],
            selected: None,
            select_request: None,
            started: false,
            nav_direction: [0; 2],
            nav_next: 0.0,
            nav_repeats: 0,
            free_move: None,
            time: 0.0,
            ui_hit: None,
            ui_canvases: BTreeSet::new(),
        }
    }

    /// The pointer of the last frame.
    pub fn pointer(&self) -> &PointerInput {
        &self.pointer
    }

    /// The UI hit for the next step: the topmost UI object under the
    /// pointer with its distance (0: on the screen, before the scene), and
    /// the canvases with Graphic Raycasters.
    /// Lines the wheel turned since the last step, for somebody who takes
    /// them away from everybody else.
    pub(crate) fn take_scroll(&mut self) -> f32 {
        std::mem::take(&mut self.scroll)
    }

    pub fn set_ui_hit(&mut self, hit: Option<(u32, f32)>, canvases: BTreeSet<u32>) {
        self.ui_hit = hit;
        self.ui_canvases = canvases;
    }

    pub fn components(&self) -> &EventComponents {
        &self.components
    }

    /// Take the event components of other objects in.
    pub fn absorb(&mut self, other: Self) {
        for id in other.components.objects() {
            self.components.copy_object(&other.components, id, id);
        }
        self.cameras.extend(other.cameras);
    }

    /// Take the event components off an object.
    pub fn split(&mut self, node: u32) -> Self {
        let out = self.components.rekey(|id| (id == node).then_some(id));
        self.components.retain(|id| id != node);
        self.hovered.retain(|id| *id != node);
        self.selected = self.selected.filter(|id| *id != node);
        let camera = self.cameras.get(&node).map(|fov| (node, *fov));
        Self::new(out, camera.into_iter().collect())
    }

    /// Whether events are processed (an Event System with its module).
    pub fn active(&self) -> bool {
        self.components
            .event_system()
            .is_some_and(|id| self.components.input_modules.contains_key(&id))
    }

    /// The host's pointer for this frame. Button edges are kept until the
    /// next fixed step, so a quick click between steps is not lost.
    pub fn set_pointer(&mut self, pointer: PointerInput) {
        let finite = pointer
            .position
            .iter()
            .chain(&pointer.size)
            .all(|v| v.is_finite())
            && pointer.scroll.is_finite();
        if !finite {
            return;
        }
        for button in 0..3 {
            let down = pointer.buttons[button];
            // A press counts when it starts over the view; a release anywhere.
            let press = pointer.pressed[button] || (down && !self.held[button]);
            if press && pointer.inside && !self.held[button] {
                self.downs[button] = true;
                self.held[button] = true;
            }
            let release = pointer.released[button] || !down;
            if release && self.held[button] {
                self.ups[button] = true;
                self.held[button] = down && !pointer.released[button];
            }
        }
        if pointer.inside {
            self.scroll += pointer.scroll.clamp(-100.0, 100.0);
        }
        self.pointer = pointer;
    }

    /// The object under the pointer and the selected object.
    pub fn hovered(&self) -> Option<u32> {
        self.hit.map(|hit| hit.node)
    }

    pub fn selected(&self) -> Option<u32> {
        self.selected
    }

    /// Whether the next step takes a press of the left button. The pointer
    /// itself stays pressed for all the steps of a frame.
    pub fn press_waits(&self) -> bool {
        self.downs[0]
    }

    /// The move from the selected object no script took (right and up are
    /// positive), for the controls.
    pub fn take_move(&mut self) -> Option<(u32, [i8; 2])> {
        self.free_move.take()
    }

    /// Select an object (`None`: nothing) at the next step.
    pub fn request_select(&mut self, node: Option<u32>) {
        self.select_request = Some(node);
    }

    pub fn reset(&mut self) {
        let components = std::mem::take(&mut self.components);
        let cameras = std::mem::take(&mut self.cameras);
        *self = Self::new(components, cameras);
    }

    /// One fixed step: raycast, compare with the last step and return the
    /// events, bubbled to the object that `handles` them. `input` gives an
    /// action's value and whether it was pressed this step.
    pub fn step(
        &mut self,
        dt: f32,
        scene: &(impl EventScene + ?Sized),
        raycast: impl Fn(Vec3, Vec3, f32, u32) -> Option<(u32, f32)>,
        handles: impl Fn(u32, EventKind) -> bool,
        input: impl Fn(&str) -> Option<(f32, bool)>,
    ) -> Vec<Dispatch> {
        self.time += dt.max(0.0);
        let mut out = Vec::new();
        if !self.active() {
            self.downs = [false; 3];
            self.ups = [false; 3];
            self.scroll = 0.0;
            return out;
        }
        let system = self
            .components
            .event_systems
            .values()
            .next()
            .copied()
            .unwrap_or_default();
        let module = self
            .components
            .input_modules
            .values()
            .next()
            .cloned()
            .unwrap_or_default();
        // The first object from `node` up its parents that handles `kind`.
        let handler = |node: u32, kind: EventKind| {
            let mut current = Some(node);
            let mut steps = 0;
            while let Some(id) = current {
                if scene.alive(id) && handles(id, kind) {
                    return Some(id);
                }
                steps += 1;
                if steps > 64 {
                    break;
                }
                current = scene.parent(id);
            }
            None
        };
        let mut push = |node: Option<u32>, data: EventData| {
            if let Some(node) = node {
                if out.len() < MAX_EVENTS_PER_STEP {
                    out.push(Dispatch { node, data });
                }
            }
        };
        // Selection: the first object when the game starts, then requests.
        if !self.started {
            self.started = true;
            if let Some(first) = system.first_selected.filter(|id| scene.alive(*id)) {
                self.select_request = Some(Some(first));
            }
        }
        if self.selected.is_some_and(|id| !scene.alive(id)) {
            self.selected = None;
        }
        let select = |runtime: &mut Self,
                      next: Option<u32>,
                      push: &mut dyn FnMut(Option<u32>, EventData)| {
            if runtime.selected == next {
                return;
            }
            if let Some(old) = runtime.selected {
                push(
                    handler(old, EventKind::Deselect),
                    EventData::new(EventKind::Deselect),
                );
            }
            runtime.selected = next;
            if let Some(new) = next {
                push(
                    handler(new, EventKind::Select),
                    EventData::new(EventKind::Select),
                );
            }
        };
        if let Some(request) = self.select_request.take() {
            select(self, request.filter(|id| scene.alive(*id)), &mut push);
        }
        // What is under the pointer.
        let position = self.pointer.position;
        let delta = self.last_position.map_or([0.0; 2], |last| {
            [position[0] - last[0], position[1] - last[1]]
        });
        let moved = delta != [0.0; 2];
        self.last_position = Some(position);
        let hit = if self.pointer.inside {
            self.raycast(scene, &raycast)
        } else {
            None
        };
        self.hit = hit;
        let base = |kind: EventKind| EventData {
            position,
            delta,
            point: hit.map(|hit| hit.point.to_array()),
            distance: hit.map_or(0.0, |hit| hit.distance),
            ..EventData::new(kind)
        };
        // Enter and exit along the hierarchy (common parents stay entered).
        let chain = |node: Option<u32>| {
            let mut chain = Vec::new();
            let mut current = node;
            while let Some(id) = current {
                if chain.len() > 64 || chain.contains(&id) {
                    break;
                }
                chain.push(id);
                current = scene.parent(id);
            }
            chain
        };
        let hovered = chain(hit.map(|hit| hit.node));
        for &old in &self.hovered {
            if !hovered.contains(&old) && scene.alive(old) && handles(old, EventKind::PointerExit) {
                push(Some(old), base(EventKind::PointerExit));
            }
        }
        for &new in hovered.iter().rev() {
            if !self.hovered.contains(&new) && handles(new, EventKind::PointerEnter) {
                push(Some(new), base(EventKind::PointerEnter));
            }
        }
        self.hovered = hovered;
        // Presses, clicks and drags of each button.
        for button in 0..3 {
            let with_button = |kind: EventKind| EventData {
                button: button as u8,
                ..base(kind)
            };
            if std::mem::take(&mut self.downs[button]) {
                if let Some(hit) = hit {
                    let target = handler(hit.node, EventKind::PointerDown)
                        .or_else(|| handler(hit.node, EventKind::PointerClick))
                        .unwrap_or(hit.node);
                    push(
                        handler(hit.node, EventKind::PointerDown),
                        with_button(EventKind::PointerDown),
                    );
                    push(
                        handler(hit.node, EventKind::InitializePotentialDrag),
                        with_button(EventKind::InitializePotentialDrag),
                    );
                    if button == 0 {
                        // Selection follows the pressed object when it cares.
                        let next = handler(hit.node, EventKind::Select);
                        select(self, next, &mut push);
                    }
                    self.presses[button] = Some(Press {
                        target,
                        raw: hit.node,
                        start: position,
                        dragging: None,
                    });
                } else if button == 0 {
                    select(self, None, &mut push);
                }
            }
            if let Some(mut press) = self.presses[button] {
                let travel = Vec2::from(position).distance(Vec2::from(press.start));
                if press.dragging.is_none() && travel >= system.drag_threshold {
                    if let Some(dragged) = handler(press.raw, EventKind::BeginDrag)
                        .or_else(|| handler(press.raw, EventKind::Drag))
                    {
                        push(Some(dragged), with_button(EventKind::BeginDrag));
                        press.dragging = Some(dragged);
                    }
                }
                if let Some(dragged) = press.dragging.filter(|_| moved) {
                    if handles(dragged, EventKind::Drag) {
                        push(Some(dragged), with_button(EventKind::Drag));
                    }
                }
                self.presses[button] = Some(press);
            }
            if std::mem::take(&mut self.ups[button]) {
                if let Some(press) = self.presses[button].take() {
                    if scene.alive(press.target) && handles(press.target, EventKind::PointerUp) {
                        push(Some(press.target), with_button(EventKind::PointerUp));
                    }
                    let over = hit.and_then(|hit| handler(hit.node, EventKind::PointerClick));
                    if press.dragging.is_none()
                        && over.is_some()
                        && over == handler(press.raw, EventKind::PointerClick)
                    {
                        push(
                            over,
                            EventData {
                                other: Some(press.raw),
                                ..with_button(EventKind::PointerClick)
                            },
                        );
                    }
                    if let Some(dragged) = press.dragging {
                        if let Some(hit) = hit {
                            push(
                                handler(hit.node, EventKind::Drop),
                                EventData {
                                    other: Some(dragged),
                                    ..with_button(EventKind::Drop)
                                },
                            );
                        }
                        if scene.alive(dragged) && handles(dragged, EventKind::EndDrag) {
                            push(Some(dragged), with_button(EventKind::EndDrag));
                        }
                    }
                }
            }
        }
        let scroll = std::mem::take(&mut self.scroll);
        if scroll != 0.0 {
            if let Some(hit) = hit {
                push(
                    handler(hit.node, EventKind::Scroll),
                    EventData {
                        scroll,
                        ..base(EventKind::Scroll)
                    },
                );
            }
        }
        // Navigation from the input module's actions, to the selection.
        if let Some(selected) = self.selected {
            push(
                handler(selected, EventKind::UpdateSelected),
                EventData::new(EventKind::UpdateSelected),
            );
            if system.send_navigation_events {
                let axis = |name: &str| {
                    if name.is_empty() {
                        0.0
                    } else {
                        input(name).map_or(0.0, |(value, _)| value)
                    }
                };
                let x = axis(&module.horizontal);
                // Negative is up (W in `move_z`).
                let y = -axis(&module.vertical);
                let direction = if x.abs() < 0.5 && y.abs() < 0.5 {
                    [0, 0]
                } else if x.abs() >= y.abs() {
                    [x.signum() as i8, 0]
                } else {
                    [0, y.signum() as i8]
                };
                if direction == [0, 0] {
                    self.nav_direction = direction;
                    self.nav_repeats = 0;
                } else {
                    let fire = if direction != self.nav_direction {
                        self.nav_repeats = 0;
                        true
                    } else {
                        self.time >= self.nav_next
                    };
                    self.nav_direction = direction;
                    if fire {
                        self.nav_next = self.time
                            + if self.nav_repeats == 0 {
                                module.repeat_delay
                            } else {
                                1.0 / module.actions_per_second
                            };
                        self.nav_repeats += 1;
                        let taker = handler(selected, EventKind::Move);
                        if taker.is_none() {
                            self.free_move = Some((selected, direction));
                        }
                        push(
                            taker,
                            EventData {
                                direction,
                                ..EventData::new(EventKind::Move)
                            },
                        );
                    }
                }
                let pressed =
                    |name: &str| !name.is_empty() && input(name).is_some_and(|(_, down)| down);
                if pressed(&module.submit) {
                    push(
                        handler(selected, EventKind::Submit),
                        EventData::new(EventKind::Submit),
                    );
                }
                if pressed(&module.cancel) {
                    push(
                        handler(selected, EventKind::Cancel),
                        EventData::new(EventKind::Cancel),
                    );
                }
            }
        }
        out
    }

    /// The Event Triggers, for a caller that asks about them during a step;
    /// [`Self::put_triggers`] gives them back.
    pub(crate) fn take_triggers(&mut self) -> BTreeMap<u32, EventTriggerSettings> {
        std::mem::take(&mut self.components.triggers)
    }

    pub(crate) fn put_triggers(&mut self, triggers: BTreeMap<u32, EventTriggerSettings>) {
        self.components.triggers = triggers;
    }

    /// The nearest hit of every raycaster under the pointer.
    fn raycast(
        &self,
        scene: &(impl EventScene + ?Sized),
        raycast: &impl Fn(Vec3, Vec3, f32, u32) -> Option<(u32, f32)>,
    ) -> Option<Hit> {
        let [width, height] = self.pointer.size;
        if width < 1.0 || height < 1.0 {
            return None;
        }
        let ndc = Vec2::new(
            self.pointer.position[0] / width * 2.0 - 1.0,
            1.0 - self.pointer.position[1] / height * 2.0,
        );
        let aspect = width / height;
        let mut best: Option<Hit> = None;
        let mut consider = |hit: Hit| {
            if best.is_none_or(|best| hit.distance < best.distance) {
                best = Some(hit);
            }
        };
        let world = |node: u32| scene.object(node).filter(|object| object.alive);
        for (&node, settings) in &self.components.physics_raycasters {
            let (Some(object), Some(&lens)) = (world(node), self.cameras.get(&node)) else {
                continue;
            };
            let eye = object.matrix.w_axis.truncate();
            let forward = (-object.matrix.z_axis.truncate()).normalize_or_zero();
            let up = object.matrix.y_axis.truncate().normalize_or_zero();
            let (eye, direction) = view_ray(eye, [forward, up], lens, aspect, ndc);
            if let Some((hit, distance)) =
                raycast(eye, direction, settings.max_distance, settings.event_mask)
            {
                consider(Hit {
                    node: hit,
                    distance,
                    point: eye + direction * distance,
                });
            }
        }
        if let Some(camera) = self.pointer.camera {
            let eye = Vec3::from_array(camera.eye);
            let [forward, _, up] = camera.axes();
            let lens = (camera.fov_degrees, camera.orthographic);
            let (eye, direction) = view_ray(eye, [forward, up], lens, aspect, ndc);
            for (&root, settings) in &self.components.graphic_raycasters {
                // A Canvas's raycaster hits its UI rectangles (set_ui_hit).
                if self.ui_canvases.contains(&root) {
                    continue;
                }
                let mut nearest: Option<Hit> = None;
                for object in scene.hierarchy(root) {
                    let Some((min, max)) = object.bounds else {
                        continue;
                    };
                    if settings.ignore_reversed
                        && object.matrix.z_axis.truncate().dot(forward) < 0.0
                    {
                        continue;
                    }
                    if let Some(distance) = ray_box(eye, direction, object.matrix, min, max) {
                        if nearest.is_none_or(|nearest| distance < nearest.distance) {
                            nearest = Some(Hit {
                                node: object.node,
                                distance,
                                point: eye + direction * distance,
                            });
                        }
                    }
                }
                let Some(hit) = nearest else { continue };
                if settings.blocking == Blocking::ThreeD {
                    if let Some((_, distance)) =
                        raycast(eye, direction, hit.distance, settings.blocking_mask)
                    {
                        if distance < hit.distance - 1e-3 {
                            continue;
                        }
                    }
                }
                consider(hit);
            }
        }
        if let Some((node, distance)) = self.ui_hit {
            if scene.alive(node) {
                let point = self.pointer.camera.map_or(Vec3::ZERO, |camera| {
                    let eye = Vec3::from_array(camera.eye);
                    let [forward, _, up] = camera.axes();
                    let lens = (camera.fov_degrees, camera.orthographic);
                    let (eye, direction) = view_ray(eye, [forward, up], lens, aspect, ndc);
                    eye + direction * distance
                });
                let hit = Hit {
                    node,
                    distance,
                    point,
                };
                // What is on the screen is before the whole scene.
                if distance <= 0.0 {
                    return Some(hit);
                }
                consider(hit);
            }
        }
        best
    }

    /// The pointer's ray through the camera showing the game.
    pub fn pointer_ray(&self) -> Option<(Vec3, Vec3)> {
        self.pointer.ray(self.pointer.position)
    }
}

impl PointerInput {
    /// The ray through a point of the view, from the camera showing it.
    pub fn ray(&self, position: [f32; 2]) -> Option<(Vec3, Vec3)> {
        let camera = self.camera?;
        let [width, height] = self.size;
        if width < 1.0 || height < 1.0 {
            return None;
        }
        let ndc = Vec2::new(
            position[0] / width * 2.0 - 1.0,
            1.0 - position[1] / height * 2.0,
        );
        let eye = Vec3::from_array(camera.eye);
        let [forward, _, up] = camera.axes();
        let lens = (camera.fov_degrees, camera.orthographic);
        Some(view_ray(eye, [forward, up], lens, width / height, ndc))
    }

    /// Where a world point is in the view: pixels from the top-left corner
    /// and the distance in front of the camera (negative: behind it).
    pub fn project(&self, point: Vec3) -> Option<Vec3> {
        let camera = self.camera?;
        let [width, height] = self.size;
        if width < 1.0 || height < 1.0 {
            return None;
        }
        let eye = Vec3::from_array(camera.eye);
        let [forward, right, up] = camera.axes();
        let to = point - eye;
        let depth = to.dot(forward);
        let wide = || (camera.fov_degrees.to_radians() * 0.5).tan() * depth.abs().max(1e-4);
        let scale = camera.orthographic.unwrap_or_else(wide);
        Some(Vec3::new(
            (to.dot(right) / (scale * width / height) + 1.0) * 0.5 * width,
            (1.0 - to.dot(up) / scale) * 0.5 * height,
            depth,
        ))
    }
}

/// Where a camera ray through `ndc` begins and where it goes: with half of
/// the height the camera sees everywhere, or from its eye by the angle.
fn view_ray(
    eye: Vec3,
    [forward, up]: [Vec3; 2],
    (fov, orthographic): Lens,
    aspect: f32,
    ndc: Vec2,
) -> (Vec3, Vec3) {
    let Some(half) = orthographic else {
        return (eye, ray_direction(forward, up, fov, aspect, ndc));
    };
    let right = forward.cross(up).normalize_or_zero();
    let up = right.cross(forward);
    let aside = right * ndc.x * half * aspect + up * ndc.y * half;
    (eye + aside, forward)
}

/// A camera ray through `ndc` (x right, y up, -1..1).
fn ray_direction(forward: Vec3, up: Vec3, fov_degrees: f32, aspect: f32, ndc: Vec2) -> Vec3 {
    let right = forward.cross(up).normalize_or_zero();
    let up = right.cross(forward);
    let tan = (fov_degrees.to_radians() * 0.5).tan();
    (forward + right * ndc.x * tan * aspect + up * ndc.y * tan).normalize_or_zero()
}

/// Distance along a ray to a box `min..max` in the space of `matrix`.
fn ray_box(origin: Vec3, direction: Vec3, matrix: Mat4, min: Vec3, max: Vec3) -> Option<f32> {
    if matrix.determinant().abs() < 1e-12 {
        return None;
    }
    let inverse = matrix.inverse();
    let local_origin = inverse.transform_point3(origin);
    let local_direction = inverse.transform_vector3(direction);
    let mut near = f32::NEG_INFINITY;
    let mut far = f32::INFINITY;
    for axis in 0..3 {
        let o = local_origin[axis];
        let d = local_direction[axis];
        if d.abs() < 1e-9 {
            if o < min[axis] || o > max[axis] {
                return None;
            }
            continue;
        }
        let (a, b) = ((min[axis] - o) / d, (max[axis] - o) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    if near > far || far < 0.0 {
        return None;
    }
    // The local ray is the world ray in other coordinates: the same t
    // reaches the same point, and `direction` is a unit vector.
    Some(near.max(0.0) * direction.length())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn components() -> EventComponents {
        let mut components = EventComponents::default();
        components
            .set(1, EventComponentKind::EventSystem, Some(None))
            .unwrap();
        components
            .set(1, EventComponentKind::InputModule, Some(None))
            .unwrap();
        components
            .set(2, EventComponentKind::GraphicRaycaster, Some(None))
            .unwrap();
        components
    }

    /// Two unit boxes under object 2: 3 in front (z = 0), 4 to the right.
    fn objects() -> Vec<EventObject> {
        let object = |node, parent, x: f32| EventObject {
            node,
            parent,
            matrix: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
            bounds: (node != 2).then_some((Vec3::splat(-0.5), Vec3::splat(0.5))),
            alive: true,
        };
        vec![
            object(1, None, 0.0),
            object(2, None, 0.0),
            object(3, Some(2), 0.0),
            object(4, Some(2), 3.0),
        ]
    }

    fn pointer(x: f32, down: bool) -> PointerInput {
        PointerInput {
            position: [x, 50.0],
            size: [100.0, 100.0],
            inside: true,
            buttons: [down, false, false],
            scroll: 0.0,
            camera: Some(ViewCamera {
                eye: [0.0, 0.0, 10.0],
                target: [0.0; 3],
                fov_degrees: 60.0,
                up: [0.0, 1.0, 0.0],
                orthographic: None,
            }),
            ..PointerInput::default()
        }
    }

    fn kinds(events: &[Dispatch]) -> Vec<(u32, EventKind)> {
        events
            .iter()
            .map(|event| (event.node, event.data.kind))
            .collect()
    }

    #[test]
    fn components_follow_unitys_rules() {
        let mut components = components();
        components.validate(|_| true, |_| false).unwrap();
        let mut two = components.clone();
        two.set(5, EventComponentKind::EventSystem, Some(None))
            .unwrap();
        assert!(
            two.validate(|_| true, |_| false).is_err(),
            "one Event System"
        );
        let mut lonely = components.clone();
        lonely
            .set(5, EventComponentKind::InputModule, Some(None))
            .unwrap();
        assert!(
            lonely.validate(|_| true, |_| false).is_err(),
            "module beside the system"
        );
        let mut raycaster = components.clone();
        raycaster
            .set(6, EventComponentKind::PhysicsRaycaster, Some(None))
            .unwrap();
        assert!(
            raycaster.validate(|_| true, |_| false).is_err(),
            "needs a camera"
        );
        raycaster.validate(|_| true, |id| id == 6).unwrap();
        assert!(components
            .set(
                7,
                EventComponentKind::Trigger,
                Some(Some(json!({"entries": [{"event": "pointer_click", "action": "call", "argument": "bad name"}]})))
            )
            .is_err());
        components
            .set(
                7,
                EventComponentKind::Trigger,
                Some(Some(json!({"entries": [{"event": "pointer_click", "target": 3, "action": "call", "argument": "open"}]}))),
            )
            .unwrap();
        // Deleting the target drops the entry; prefab ids are re-keyed.
        let moved = components.rekey(|id| Some(id + 100));
        assert_eq!(moved.triggers[&107].entries[0].target, Some(103));
        components.retain(|id| id != 3);
        assert!(components.triggers[&7].entries.is_empty());
        assert_eq!(
            EventKind::parse("pointer_click"),
            Some(EventKind::PointerClick)
        );
        assert_eq!(EventKind::Drop.hook(), "on_drop");
        // Saved JSON leaves out empty kinds.
        let text = serde_json::to_string(&components).unwrap();
        assert!(text.contains("event_systems") && !text.contains("physics_raycasters"));
    }

    #[test]
    fn pointer_events_bubble_click_drag_and_select() {
        let mut runtime = EventRuntime::new(components(), BTreeMap::new());
        let objects = objects();
        // Object 3 handles everything; 4 only drops; 2 (the parent) clicks.
        let handles = |node: u32, kind: EventKind| match node {
            3 => true,
            4 => kind == EventKind::Drop,
            2 => kind == EventKind::PointerClick,
            _ => false,
        };
        let none = |_: Vec3, _: Vec3, _: f32, _: u32| None;
        let input = |_: &str| None;
        let step = |runtime: &mut EventRuntime, pointer: PointerInput| {
            runtime.set_pointer(pointer);
            runtime.step(0.02, &objects[..], none, handles, input)
        };
        // Hover the centre box.
        let events = step(&mut runtime, pointer(50.0, false));
        assert_eq!(kinds(&events), [(3, EventKind::PointerEnter)]);
        assert_eq!(runtime.hovered(), Some(3));
        // Press and release in place: down, select, up, click.
        let events = step(&mut runtime, pointer(50.0, true));
        assert_eq!(
            kinds(&events),
            [
                (3, EventKind::PointerDown),
                (3, EventKind::InitializePotentialDrag),
                (3, EventKind::Select),
                (3, EventKind::UpdateSelected),
            ]
        );
        let events = step(&mut runtime, pointer(50.0, false));
        assert_eq!(
            kinds(&events),
            [
                (3, EventKind::PointerUp),
                (3, EventKind::PointerClick),
                (3, EventKind::UpdateSelected),
            ]
        );
        // Drag from the centre box onto the right one: begin, drag, drop, end.
        step(&mut runtime, pointer(50.0, true));
        let events = step(&mut runtime, pointer(70.0, true));
        assert!(kinds(&events).contains(&(3, EventKind::BeginDrag)));
        assert!(kinds(&events).contains(&(3, EventKind::Drag)));
        assert!(
            kinds(&events).contains(&(3, EventKind::PointerExit)),
            "left the box"
        );
        let far = 50.0 + 3.0 / (10.0 * (30f32.to_radians()).tan()) * 50.0;
        let events = step(&mut runtime, pointer(far, false));
        let drop = events
            .iter()
            .find(|event| event.data.kind == EventKind::Drop)
            .expect("dropped on the right box");
        assert_eq!((drop.node, drop.data.other), (4, Some(3)));
        assert!(kinds(&events).contains(&(3, EventKind::EndDrag)));
        assert!(
            !kinds(&events).contains(&(3, EventKind::PointerClick)),
            "a drag is no click"
        );
        // A click that starts and ends between two frames still counts.
        let quick = PointerInput {
            pressed: [true, false, false],
            released: [true, false, false],
            ..pointer(50.0, false)
        };
        let events = step(&mut runtime, quick);
        assert!(
            kinds(&events).contains(&(3, EventKind::PointerClick)),
            "{events:?}"
        );
        // Clicking empty space deselects.
        step(&mut runtime, pointer(5.0, true));
        assert_eq!(runtime.selected(), None);
        // Without an input module nothing is processed.
        let mut idle = components();
        idle.input_modules.clear();
        let mut runtime = EventRuntime::new(idle, BTreeMap::new());
        assert!(step(&mut runtime, pointer(50.0, true)).is_empty());
    }

    #[test]
    fn physics_hits_block_and_navigation_repeats() {
        let mut components = components();
        components
            .set(
                2,
                EventComponentKind::GraphicRaycaster,
                Some(Some(json!({"blocking": "three_d"}))),
            )
            .unwrap();
        components.event_systems.get_mut(&1).unwrap().first_selected = Some(3);
        let mut runtime = EventRuntime::new(components, BTreeMap::new());
        let objects = objects();
        let handles = |node: u32, _: EventKind| node == 3;
        // A collider 1 m in front of the box hides it.
        let wall = |_: Vec3, _: Vec3, _: f32, _: u32| Some((9, 8.0));
        runtime.set_pointer(pointer(50.0, false));
        let events = runtime.step(0.02, &objects[..], wall, handles, |_| None);
        assert_eq!(runtime.hovered(), None);
        assert_eq!(
            kinds(&events),
            [(3, EventKind::Select), (3, EventKind::UpdateSelected)],
            "first selected"
        );
        // Holding right moves once, then repeats after the delay.
        let held = |name: &str| (name == "move_x").then_some((1.0, false));
        let mut moves = 0;
        for _ in 0..50 {
            let events = runtime.step(0.02, &objects[..], |_, _, _, _| None, handles, held);
            moves += events
                .iter()
                .filter(|event| {
                    event.data.kind == EventKind::Move && event.data.direction == [1, 0]
                })
                .count();
        }
        // One second: the first move, the 0.5 s delay, then 10 per second.
        assert!((5..=7).contains(&moves), "{moves}");
        let submit = |name: &str| (name == "jump").then_some((1.0, true));
        let events = runtime.step(0.02, &objects[..], |_, _, _, _| None, handles, submit);
        assert!(kinds(&events).contains(&(3, EventKind::Submit)));
    }

    #[test]
    fn a_tilted_camera_sees_and_points_the_same_way() {
        let turn = glam::Quat::from_rotation_y(0.4) * glam::Quat::from_rotation_z(0.6);
        let eye = Vec3::new(1.0, 2.0, 3.0);
        let pointer = PointerInput {
            size: [800.0, 600.0],
            camera: Some(ViewCamera {
                eye: eye.to_array(),
                target: (eye - turn * Vec3::Z).to_array(),
                fov_degrees: 60.0,
                up: (turn * Vec3::Y).to_array(),
                orthographic: None,
            }),
            ..Default::default()
        };
        // Up on the screen is the camera's own up.
        let point = eye + turn * Vec3::new(0.0, 1.0, -5.0);
        let at = pointer.project(point).unwrap();
        assert!((at.x - 400.0).abs() < 0.01 && at.y < 250.0, "{at}");
        let (from, way) = pointer.ray([at.x, at.y]).unwrap();
        assert!(way.dot((point - from).normalize()) > 0.99999);
    }

    #[test]
    fn rays_hit_rotated_boxes_at_their_surface() {
        let matrix = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            glam::Quat::from_rotation_y(0.5),
            Vec3::new(0.0, 0.0, -5.0),
        );
        let distance = ray_box(
            Vec3::ZERO,
            -Vec3::Z,
            matrix,
            Vec3::splat(-0.5),
            Vec3::splat(0.5),
        )
        .unwrap();
        assert!(distance > 3.5 && distance < 4.0, "{distance}");
        assert!(ray_box(
            Vec3::ZERO,
            Vec3::Z,
            matrix,
            Vec3::splat(-0.5),
            Vec3::splat(0.5)
        )
        .is_none());
    }

    /// A point of the view and back, with both kinds of cameras.
    #[test]
    fn rays_go_where_points_are_seen() {
        for orthographic in [None, Some(4.0)] {
            let pointer = PointerInput {
                size: [800.0, 400.0],
                camera: Some(ViewCamera {
                    eye: [1.0, 2.0, 3.0],
                    target: [4.0, 1.0, -9.0],
                    fov_degrees: 60.0,
                    up: [0.0, 1.0, 0.0],
                    orthographic,
                }),
                ..Default::default()
            };
            for position in [[400.0, 200.0], [20.0, 30.0], [790.0, 350.0]] {
                let (from, way) = pointer.ray(position).unwrap();
                let near = pointer.project(from + way * 3.0).unwrap();
                let far = pointer.project(from + way * 300.0).unwrap();
                for seen in [near, far] {
                    assert!((seen.x - position[0]).abs() < 0.1, "{seen} {position:?}");
                    assert!((seen.y - position[1]).abs() < 0.1, "{seen} {position:?}");
                }
                assert!(far.z > near.z && near.z > 0.0);
            }
        }
    }
}
