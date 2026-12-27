//! Unity's Player Input and Player Input Manager for scene objects. Input
//! comes from devices: the keyboard with the mouse (device 0) and up to
//! four gamepads (devices 1–4). Every device has its own action state; a
//! **Player Input** object is one player paired with a device, so its
//! scripts read only that device; the **Player Input Manager** joins
//! players when a free device presses a button or the join action.
//! Scripts without a Player Input keep reading every device.
use axiom_core::{Error, Result};
use axiom_input::{ActionMap, ControlValue, InputState, MAX_CONTROLS};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Devices: 0 is the keyboard and mouse, 1–4 gamepads.
pub const MAX_DEVICES: usize = 5;
/// Players one scene can have.
pub const MAX_PLAYERS: usize = 4;

/// Which devices may drive a player (Unity's control scheme).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    /// Every device (one player).
    #[default]
    Any,
    KeyboardMouse,
    Gamepad,
}

impl Scheme {
    fn accepts(self, device: usize) -> bool {
        match self {
            Scheme::Any => true,
            Scheme::KeyboardMouse => device == 0,
            Scheme::Gamepad => device > 0,
        }
    }
}

/// How a player's scripts hear about its actions.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Behavior {
    /// `fn on_<action>(ctx, value)` on the object's script.
    #[default]
    SendMessages,
    /// The same on the object and every child.
    BroadcastMessages,
    /// Only `ctx.input` / `ctx.pressed` / `ctx.released`.
    None,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlayerInputSettings {
    pub scheme: Scheme,
    pub behavior: Behavior,
}

/// When the manager joins players.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinBehavior {
    /// Any button of a free device.
    #[default]
    ButtonPressed,
    /// The join action of a free device.
    JoinAction,
    /// Scripts: `ctx.join_player = device`.
    Manually,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlayerInputManagerSettings {
    pub join_behavior: JoinBehavior,
    pub join_action: String,
    pub max_players: u32,
    pub joining_enabled: bool,
    /// A player whose gamepad is unplugged leaves.
    pub leave_on_disconnect: bool,
}

impl Default for PlayerInputManagerSettings {
    fn default() -> Self {
        Self {
            join_behavior: JoinBehavior::ButtonPressed,
            join_action: "jump".into(),
            max_players: 4,
            joining_enabled: true,
            leave_on_disconnect: true,
        }
    }
}

impl PlayerInputManagerSettings {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_PLAYERS as u32).contains(&self.max_players)
            || self.join_action.len() > 64
            || !self
                .join_action
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || (self.join_behavior == JoinBehavior::JoinAction && self.join_action.is_empty())
        {
            return Err(Error("invalid player input manager".into()));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlayerComponentKind {
    PlayerInput,
    Manager,
}

impl PlayerComponentKind {
    pub const ALL: [PlayerComponentKind; 2] = [
        PlayerComponentKind::PlayerInput,
        PlayerComponentKind::Manager,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PlayerComponentKind::PlayerInput => "player_input",
            PlayerComponentKind::Manager => "player_input_manager",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PlayerComponentKind::PlayerInput => "Player Input",
            PlayerComponentKind::Manager => "Player Input Manager",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// Player Input and Player Input Manager components by object id.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlayerComponents {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub players: BTreeMap<u32, PlayerInputSettings>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub managers: BTreeMap<u32, PlayerInputManagerSettings>,
}

impl PlayerComponents {
    pub fn is_empty(&self) -> bool {
        self.players.is_empty() && self.managers.is_empty()
    }

    pub fn has(&self, id: u32, kind: PlayerComponentKind) -> bool {
        match kind {
            PlayerComponentKind::PlayerInput => self.players.contains_key(&id),
            PlayerComponentKind::Manager => self.managers.contains_key(&id),
        }
    }

    pub fn kinds(&self, id: u32) -> Vec<PlayerComponentKind> {
        PlayerComponentKind::ALL
            .into_iter()
            .filter(|&kind| self.has(id, kind))
            .collect()
    }

    pub fn objects(&self) -> std::collections::BTreeSet<u32> {
        self.players
            .keys()
            .chain(self.managers.keys())
            .copied()
            .collect()
    }

    pub fn get(&self, id: u32, kind: PlayerComponentKind) -> Option<Value> {
        match kind {
            PlayerComponentKind::PlayerInput => self
                .players
                .get(&id)
                .and_then(|v| serde_json::to_value(v).ok()),
            PlayerComponentKind::Manager => self
                .managers
                .get(&id)
                .and_then(|v| serde_json::to_value(v).ok()),
        }
    }

    /// Add or replace from JSON (`Some(None)`: defaults) or remove (`None`).
    pub fn set(
        &mut self,
        id: u32,
        kind: PlayerComponentKind,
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
        match (kind, settings) {
            (PlayerComponentKind::PlayerInput, None) => {
                self.players
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no Player Input".into()))?;
            }
            (PlayerComponentKind::Manager, None) => {
                self.managers
                    .remove(&id)
                    .ok_or_else(|| Error("the object has no Player Input Manager".into()))?;
            }
            (PlayerComponentKind::PlayerInput, Some(value)) => {
                self.players.insert(id, parse(value)?);
            }
            (PlayerComponentKind::Manager, Some(value)) => {
                let settings: PlayerInputManagerSettings = parse(value)?;
                settings.validate()?;
                self.managers.insert(id, settings);
            }
        }
        Ok(())
    }

    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.players.retain(|id, _| keep(*id));
        self.managers.retain(|id, _| keep(*id));
    }

    /// Copy `source`'s components of `from` onto `to`; a scene keeps one
    /// manager, so a copy leaves it out when there is one.
    pub fn copy_object(&mut self, from: &PlayerComponents, source: u32, to: u32) {
        if let Some(settings) = from.players.get(&source) {
            if self.players.len() < MAX_PLAYERS {
                self.players.insert(to, *settings);
            }
        }
        if self.managers.is_empty() {
            if let Some(settings) = from.managers.get(&source) {
                self.managers.insert(to, settings.clone());
            }
        }
    }

    pub fn rekey(&self, map: impl Fn(u32) -> Option<u32>) -> PlayerComponents {
        PlayerComponents {
            players: self
                .players
                .iter()
                .filter_map(|(id, settings)| map(*id).map(|id| (id, *settings)))
                .collect(),
            managers: self
                .managers
                .iter()
                .filter_map(|(id, settings)| map(*id).map(|id| (id, settings.clone())))
                .collect(),
        }
    }

    /// At most four players and one manager, on known objects.
    pub fn validate(&self, known: impl Fn(u32) -> bool) -> Result<()> {
        if self.players.len() > MAX_PLAYERS {
            return Err(Error(format!(
                "a scene has at most {MAX_PLAYERS} Player Inputs"
            )));
        }
        if self.managers.len() > 1 {
            return Err(Error("a scene has one Player Input Manager".into()));
        }
        if self.objects().into_iter().any(|id| !known(id)) {
            return Err(Error("input component on an unknown object".into()));
        }
        self.managers
            .values()
            .try_for_each(PlayerInputManagerSettings::validate)
    }
}

/// A joined or waiting player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerView {
    /// The Player Input object.
    pub node: u32,
    /// Player number from 0, in join order.
    pub index: Option<u32>,
    /// The paired device (`None`: not joined; `Some(None)`: every device).
    pub device: Option<Option<usize>>,
}

impl PlayerView {
    pub fn joined(&self) -> bool {
        self.device.is_some()
    }

    /// "keyboard", "gamepad1"…, "any" or "".
    pub fn device_name(&self) -> String {
        match self.device {
            None => String::new(),
            Some(None) => "any".into(),
            Some(Some(0)) => "keyboard".into(),
            Some(Some(pad)) => format!("gamepad{pad}"),
        }
    }
}

/// Something for scripts after a step.
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerMessage {
    /// `on_<action>(ctx, value)` on `node`.
    Action {
        node: u32,
        function: String,
        value: f32,
    },
    /// `on_player_joined` / `on_player_left` on the manager.
    Joined {
        manager: u32,
        player: PlayerView,
    },
    Left {
        manager: u32,
        player: PlayerView,
    },
}

/// Runtime of the scene's players and devices.
pub struct PlayerRuntime {
    components: PlayerComponents,
    /// Each device's action state (rebuilt when the action map changes).
    devices: Vec<InputState>,
    raw: Vec<[f32; MAX_CONTROLS]>,
    connected: [bool; MAX_DEVICES],
    map: Option<ActionMap>,
    players: Vec<PlayerView>,
    next_index: u32,
    started: bool,
    join_requests: Vec<usize>,
    /// Action values at the previous step: each device, then the shared
    /// state (axis messages are sent when a value changes).
    previous: Vec<Vec<f32>>,
}

impl Default for PlayerRuntime {
    fn default() -> Self {
        Self::new(PlayerComponents::default())
    }
}

impl PlayerRuntime {
    pub fn new(components: PlayerComponents) -> Self {
        let players = components
            .players
            .keys()
            .map(|&node| PlayerView {
                node,
                index: None,
                device: None,
            })
            .collect();
        let mut connected = [false; MAX_DEVICES];
        connected[0] = true;
        Self {
            components,
            devices: Vec::new(),
            raw: vec![[0.0; MAX_CONTROLS]; MAX_DEVICES],
            connected,
            map: None,
            players,
            next_index: 0,
            started: false,
            join_requests: Vec::new(),
            previous: vec![Vec::new(); MAX_DEVICES + 1],
        }
    }

    /// Take the Player Inputs of other objects in.
    pub fn absorb(&mut self, other: &PlayerComponents) {
        for id in other.objects() {
            self.components.copy_object(other, id, id);
            if other.players.contains_key(&id) && self.player(id).is_none() {
                self.players.push(PlayerView {
                    node: id,
                    index: None,
                    device: None,
                });
            }
        }
    }

    pub fn retain(&mut self, keep: impl Fn(u32) -> bool) {
        self.components.retain(&keep);
        self.players.retain(|player| keep(player.node));
    }

    pub fn components(&self) -> &PlayerComponents {
        &self.components
    }

    pub fn players(&self) -> &[PlayerView] {
        &self.players
    }

    pub fn player(&self, node: u32) -> Option<&PlayerView> {
        self.players.iter().find(|player| player.node == node)
    }

    /// Every device as of this frame (see [`InputState::sample_frame`]).
    pub fn sample_frame(&mut self) {
        self.devices.iter_mut().for_each(InputState::sample_frame);
    }

    /// The action state of a device.
    pub fn device(&self, device: usize) -> Option<&InputState> {
        self.devices.get(device)
    }

    fn ensure_map(&mut self, map: &ActionMap) -> Result<()> {
        if self.map.as_ref() != Some(map) && !self.devices.is_empty() {
            // The player chose other keys: what is held stays held.
            for state in &mut self.devices {
                state.rebind(map.clone())?;
            }
            self.map = Some(map.clone());
        } else if self.map.as_ref() != Some(map) {
            self.devices = (0..MAX_DEVICES)
                .map(|_| InputState::new(map.clone()))
                .collect::<Result<_>>()?;
            for (state, raw) in self.devices.iter_mut().zip(&self.raw) {
                let updates: Vec<ControlValue> = raw
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| **value != 0.0)
                    .map(|(control, &value)| ControlValue {
                        control: control as u16,
                        value,
                    })
                    .collect();
                state.set_controls(&updates)?;
            }
            self.map = Some(map.clone());
        }
        Ok(())
    }

    /// Controls of one device; returns the merged value of each updated
    /// control over every device (the strongest), for the shared state.
    pub fn set_device_controls(
        &mut self,
        device: usize,
        updates: &[ControlValue],
        map: &ActionMap,
    ) -> Result<Vec<ControlValue>> {
        if device >= MAX_DEVICES {
            return Err(Error("unknown input device".into()));
        }
        self.ensure_map(map)?;
        self.devices[device].set_controls(updates)?;
        for update in updates {
            self.raw[device][usize::from(update.control)] = update.value;
        }
        if device > 0 {
            self.connected[device] = true;
        }
        Ok(updates
            .iter()
            .map(|update| {
                let index = usize::from(update.control);
                let value = self
                    .raw
                    .iter()
                    .map(|raw| raw[index])
                    .fold(0.0_f32, |best, value| {
                        if value.abs() > best.abs() {
                            value
                        } else {
                            best
                        }
                    });
                ControlValue {
                    control: update.control,
                    value,
                }
            })
            .collect())
    }

    /// A gamepad was plugged in or out (its controls are released).
    pub fn set_connected(&mut self, device: usize, connected: bool) {
        if (1..MAX_DEVICES).contains(&device) {
            self.connected[device] = connected;
            if !connected {
                self.raw[device] = [0.0; MAX_CONTROLS];
                if let Some(state) = self.devices.get_mut(device) {
                    state.clear_controls();
                }
            }
        }
    }

    /// Join the next player with `device` (a script's `ctx.join_player`).
    pub fn request_join(&mut self, device: usize) {
        if device < MAX_DEVICES && self.join_requests.len() < MAX_DEVICES {
            self.join_requests.push(device);
        }
    }

    pub fn reset(&mut self) {
        for player in &mut self.players {
            player.index = None;
            player.device = None;
        }
        self.next_index = 0;
        self.started = false;
        self.join_requests.clear();
        for state in &mut self.devices {
            state.reset_controls();
        }
    }

    fn join(
        &mut self,
        device: Option<usize>,
        manager: Option<u32>,
        out: &mut Vec<PlayerMessage>,
    ) -> bool {
        let max = self
            .components
            .managers
            .values()
            .next()
            .map_or(MAX_PLAYERS as u32, |manager| manager.max_players);
        if self.players.iter().filter(|player| player.joined()).count() as u32 >= max {
            return false;
        }
        let components = &self.components;
        let Some(player) = self.players.iter_mut().find(|player| {
            !player.joined()
                && device.is_none_or(|device| {
                    components
                        .players
                        .get(&player.node)
                        .is_some_and(|settings| settings.scheme.accepts(device))
                })
        }) else {
            return false;
        };
        player.device = Some(device);
        player.index = Some(self.next_index);
        self.next_index += 1;
        if let Some(manager) = manager {
            out.push(PlayerMessage::Joined {
                manager,
                player: player.clone(),
            });
        }
        true
    }

    /// One fixed step: sample every device, join and leave players and
    /// list the action messages for their scripts. `children` gives an
    /// object's descendants (broadcast messages).
    pub fn step(
        &mut self,
        map: &ActionMap,
        shared: &InputState,
        children: impl Fn(u32) -> Vec<u32>,
    ) -> Result<Vec<PlayerMessage>> {
        self.ensure_map(map)?;
        for (state, previous) in self.devices.iter_mut().zip(&mut self.previous) {
            *previous = state.iter().map(|(_, value)| value.value).collect();
            state.sample()?;
        }
        let mut out = Vec::new();
        let manager = self
            .components
            .managers
            .iter()
            .next()
            .map(|(&id, settings)| (id, settings.clone()));
        if !self.started {
            self.started = true;
            if manager.is_none() {
                // No manager: every player plays from the start, with the
                // keyboard, the next gamepad or every device by its scheme.
                let mut next_pad = 1;
                let mut keyboard_taken = false;
                for player in &mut self.players {
                    let scheme = self.components.players[&player.node].scheme;
                    let device = match scheme {
                        Scheme::Any => Some(None),
                        Scheme::KeyboardMouse if !keyboard_taken => {
                            keyboard_taken = true;
                            Some(Some(0))
                        }
                        Scheme::Gamepad if next_pad < MAX_DEVICES => {
                            next_pad += 1;
                            Some(Some(next_pad - 1))
                        }
                        _ => None,
                    };
                    if device.is_some() {
                        player.device = device;
                        player.index = Some(self.next_index);
                        self.next_index += 1;
                    }
                }
            }
        }
        if let Some((manager, settings)) = &manager {
            // Leaving: unplugged gamepads.
            if settings.leave_on_disconnect {
                for player in &mut self.players {
                    if let Some(Some(device)) = player.device {
                        if !self.connected[device] {
                            let left = player.clone();
                            player.device = None;
                            out.push(PlayerMessage::Left {
                                manager: *manager,
                                player: left,
                            });
                        }
                    }
                }
            }
            // Joining: a free device presses a button or the join action.
            let mut joins: Vec<usize> = std::mem::take(&mut self.join_requests);
            if settings.joining_enabled && settings.join_behavior != JoinBehavior::Manually {
                for (device, state) in self.devices.iter().enumerate() {
                    let paired = self
                        .players
                        .iter()
                        .any(|player| player.device == Some(Some(device)));
                    if paired || !self.connected[device] {
                        continue;
                    }
                    let wants = match settings.join_behavior {
                        JoinBehavior::ButtonPressed => state.iter().any(|(_, value)| value.pressed),
                        JoinBehavior::JoinAction => state
                            .action(&settings.join_action)
                            .is_ok_and(|value| value.pressed),
                        JoinBehavior::Manually => false,
                    };
                    if wants {
                        joins.push(device);
                    }
                }
            }
            if settings.joining_enabled {
                for device in joins {
                    let paired = self
                        .players
                        .iter()
                        .any(|player| player.device == Some(Some(device)));
                    if !paired {
                        self.join(Some(device), Some(*manager), &mut out);
                    }
                }
            }
        }
        // Action messages for the players' scripts: presses, releases and
        // changed values.
        let shared_previous = std::mem::take(&mut self.previous[MAX_DEVICES]);
        for player in &self.players {
            let Some(device) = player.device else {
                continue;
            };
            let settings = self.components.players[&player.node];
            if settings.behavior == Behavior::None {
                continue;
            }
            let (state, previous) = match device {
                Some(device) => (&self.devices[device], &self.previous[device]),
                None => (shared, &shared_previous),
            };
            let mut targets = vec![player.node];
            if settings.behavior == Behavior::BroadcastMessages {
                targets.extend(children(player.node));
            }
            for (index, (name, value)) in state.iter().enumerate() {
                let changed = previous.get(index).is_none_or(|old| *old != value.value);
                if value.pressed || value.released || changed {
                    for &node in &targets {
                        out.push(PlayerMessage::Action {
                            node,
                            function: format!("on_{name}"),
                            value: value.value,
                        });
                    }
                }
            }
        }
        self.previous[MAX_DEVICES] = shared.iter().map(|(_, value)| value.value).collect();
        Ok(out)
    }

    /// The action state a player's scripts read: its device, every device
    /// (`shared`) for scheme Any, nothing while waiting to join.
    pub fn input_for<'a>(
        &'a self,
        node: u32,
        shared: &'a InputState,
    ) -> Option<Option<&'a InputState>> {
        let player = self.player(node)?;
        Some(match player.device {
            None => None,
            Some(None) => Some(shared),
            Some(Some(device)) => self.devices.get(device),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axiom_input::{Action, Binding};
    use serde_json::json;

    fn map() -> ActionMap {
        ActionMap {
            version: 1,
            actions: vec![
                Action {
                    name: "jump".into(),
                    bindings: vec![
                        Binding {
                            control: 0,
                            scale: 1.0,
                        },
                        Binding {
                            control: 1,
                            scale: 1.0,
                        },
                    ],
                },
                Action {
                    name: "move_x".into(),
                    bindings: vec![Binding {
                        control: 2,
                        scale: 1.0,
                    }],
                },
            ],
        }
    }

    fn press(control: u16, value: f32) -> [ControlValue; 1] {
        [ControlValue { control, value }]
    }

    #[test]
    fn components_validate() {
        let mut components = PlayerComponents::default();
        for id in 1..=4 {
            components
                .set(id, PlayerComponentKind::PlayerInput, Some(None))
                .unwrap();
        }
        components.validate(|_| true).unwrap();
        components
            .set(5, PlayerComponentKind::PlayerInput, Some(None))
            .unwrap();
        assert!(
            components.validate(|_| true).is_err(),
            "four players at most"
        );
        components.players.remove(&5);
        components
            .set(
                9,
                PlayerComponentKind::Manager,
                Some(Some(json!({"max_players": 2}))),
            )
            .unwrap();
        assert!(components
            .set(
                9,
                PlayerComponentKind::Manager,
                Some(Some(json!({"max_players": 9})))
            )
            .is_err());
        components
            .set(8, PlayerComponentKind::Manager, Some(None))
            .unwrap();
        assert!(components.validate(|_| true).is_err(), "one manager");
        let moved = components.rekey(|id| Some(id + 10));
        assert!(moved.players.contains_key(&11));
        assert_eq!(
            PlayerComponentKind::parse("player_input_manager"),
            Some(PlayerComponentKind::Manager)
        );
    }

    #[test]
    fn devices_drive_their_own_players_and_merge_for_the_rest() {
        let mut components = PlayerComponents::default();
        components
            .set(
                1,
                PlayerComponentKind::PlayerInput,
                Some(Some(json!({"scheme": "keyboard_mouse"}))),
            )
            .unwrap();
        components
            .set(
                2,
                PlayerComponentKind::PlayerInput,
                Some(Some(json!({"scheme": "gamepad"}))),
            )
            .unwrap();
        let mut runtime = PlayerRuntime::new(components);
        let map = map();
        let shared = InputState::new(map.clone()).unwrap();
        // Without a manager both play from the start.
        runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        assert_eq!(runtime.player(1).unwrap().device, Some(Some(0)));
        assert_eq!(runtime.player(2).unwrap().device, Some(Some(1)));
        // The gamepad's jump reaches only player 2; the shared state sees it.
        let merged = runtime
            .set_device_controls(1, &press(1, 1.0), &map)
            .unwrap();
        assert_eq!(merged[0].value, 1.0);
        let messages = runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        assert!(messages.contains(&PlayerMessage::Action {
            node: 2,
            function: "on_jump".into(),
            value: 1.0
        }));
        assert!(!messages
            .iter()
            .any(|message| matches!(message, PlayerMessage::Action { node: 1, .. })));
        let input = runtime.input_for(2, &shared).unwrap().unwrap();
        assert!(input.action("jump").unwrap().active);
        assert!(
            !runtime
                .input_for(1, &shared)
                .unwrap()
                .unwrap()
                .action("jump")
                .unwrap()
                .active
        );
        // The keyboard holding the same control keeps the merged value.
        runtime
            .set_device_controls(0, &press(1, 1.0), &map)
            .unwrap();
        let merged = runtime
            .set_device_controls(1, &press(1, 0.0), &map)
            .unwrap();
        assert_eq!(merged[0].value, 1.0);
    }

    #[test]
    fn the_manager_joins_free_devices_and_unplugged_players_leave() {
        let mut components = PlayerComponents::default();
        for id in [1, 2] {
            components
                .set(id, PlayerComponentKind::PlayerInput, Some(None))
                .unwrap();
        }
        components
            .set(
                9,
                PlayerComponentKind::Manager,
                Some(Some(
                    json!({"join_behavior": "join_action", "max_players": 2}),
                )),
            )
            .unwrap();
        let mut runtime = PlayerRuntime::new(components);
        let map = map();
        let shared = InputState::new(map.clone()).unwrap();
        runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        assert!(!runtime.player(1).unwrap().joined(), "waiting for a device");
        // A gamepad presses jump: player 0 joins with it.
        runtime
            .set_device_controls(2, &press(0, 1.0), &map)
            .unwrap();
        let messages = runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        let joined = messages
            .iter()
            .find_map(|message| match message {
                PlayerMessage::Joined { manager: 9, player } => Some(player.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            (joined.node, joined.index, joined.device_name().as_str()),
            (1, Some(0), "gamepad2")
        );
        // The same device does not join twice; the keyboard joins the second.
        runtime
            .set_device_controls(2, &press(0, 0.0), &map)
            .unwrap();
        runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        runtime
            .set_device_controls(2, &press(0, 1.0), &map)
            .unwrap();
        runtime
            .set_device_controls(0, &press(1, 1.0), &map)
            .unwrap();
        runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        assert_eq!(runtime.player(2).unwrap().device, Some(Some(0)));
        // Unplugging the gamepad: its player leaves.
        runtime.set_connected(2, false);
        let messages = runtime.step(&map, &shared, |_| Vec::new()).unwrap();
        assert!(messages.iter().any(|message| matches!(message, PlayerMessage::Left { manager: 9, player } if player.node == 1)));
        assert!(!runtime.player(1).unwrap().joined());
        runtime.reset();
        assert!(!runtime.player(2).unwrap().joined());
    }
}
