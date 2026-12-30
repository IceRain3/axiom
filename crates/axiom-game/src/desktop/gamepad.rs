//! Optional physical controller input, outside the fixed simulation loop.
use super::{reserve, DesktopControls};
use crate::runtime::GameRuntime;
use axiom_core::{Error, Result};
use axiom_input::{ControlValue, MAX_CONTROLS};
use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};

const MAX_EVENTS_PER_FRAME: usize = 256;

/// The system's gamepads. Opening them starts threads that go on as long as
/// the process does, so whoever is done leaves them to the next one.
struct Pads(Option<Gilrs>);

static SPARE: std::sync::Mutex<Option<Gilrs>> = std::sync::Mutex::new(None);

impl Pads {
    fn open() -> Result<Self> {
        let spare = SPARE.lock().ok().and_then(|mut spare| spare.take());
        let mut gilrs = match spare {
            Some(gilrs) => gilrs,
            None => Gilrs::new().map_err(|error| Error(error.to_string()))?,
        };
        // What was pressed before is nobody's any more.
        while gilrs.next_event().is_some() {}
        Ok(Self(Some(gilrs)))
    }
}

impl Drop for Pads {
    fn drop(&mut self) {
        if let Ok(mut spare) = SPARE.lock() {
            *spare = self.0.take();
        }
    }
}

impl std::ops::Deref for Pads {
    type Target = Gilrs;
    fn deref(&self) -> &Gilrs {
        self.0.as_ref().expect("held until the end")
    }
}

impl std::ops::DerefMut for Pads {
    fn deref_mut(&mut self) -> &mut Gilrs {
        self.0.as_mut().expect("held until the end")
    }
}

/// A single selected controller, with signed axes and digital button slots.
/// Slots must be distinct from keyboard and mouse slots.
#[derive(Clone)]
pub struct GamepadControls {
    pub axes: Vec<(Axis, u16)>,
    pub buttons: Vec<(Button, u16)>,
    pub dead_zone: f32,
}

impl Default for GamepadControls {
    fn default() -> Self {
        Self {
            axes: vec![(Axis::LeftStickX, 4), (Axis::LeftStickY, 5)],
            buttons: vec![(Button::South, 6), (Button::East, 7)],
            dead_zone: 0.15,
        }
    }
}

impl GamepadControls {
    pub fn validate(&self, desktop: &DesktopControls) -> Result<()> {
        desktop.validate()?;
        if !(0.0..=0.9).contains(&self.dead_zone)
            || self.axes.len() > MAX_CONTROLS
            || self.buttons.len() > MAX_CONTROLS
        {
            return Err(Error("invalid gamepad mapping or dead zone".into()));
        }
        let mut used = [false; MAX_CONTROLS];
        for &(_, slot) in &desktop.keyboard {
            used[usize::from(slot)] = true;
        }
        for &(_, slot) in &desktop.mouse {
            used[usize::from(slot)] = true;
        }
        for (index, &(axis, slot)) in self.axes.iter().enumerate() {
            if self.axes[..index].iter().any(|&(other, _)| other == axis)
                || !reserve(&mut used, slot)
            {
                return Err(Error("invalid or duplicate gamepad axis binding".into()));
            }
        }
        for (index, &(button, slot)) in self.buttons.iter().enumerate() {
            if self.buttons[..index]
                .iter()
                .any(|&(other, _)| other == button)
                || !reserve(&mut used, slot)
            {
                return Err(Error("invalid or duplicate gamepad button binding".into()));
            }
        }
        Ok(())
    }
}

fn normalize(value: f32, dead_zone: f32) -> f32 {
    if !value.is_finite() {
        return 0.0;
    }
    let value = value.clamp(-1.0, 1.0);
    value.signum() * ((value.abs() - dead_zone).max(0.0) / (1.0 - dead_zone))
}

pub(super) struct GamepadInput {
    gilrs: Pads,
    controls: GamepadControls,
    active: Option<GamepadId>,
}

impl GamepadInput {
    pub(super) fn new(controls: GamepadControls, desktop: &DesktopControls) -> Result<Self> {
        controls.validate(desktop)?;
        let gilrs = Pads::open()?;
        Ok(Self {
            gilrs,
            controls,
            active: None,
        })
    }

    fn clear(&self, runtime: &mut GameRuntime) -> Result<()> {
        let mut updates = [ControlValue {
            control: 0,
            value: 0.0,
        }; MAX_CONTROLS];
        let mut count = 0;
        for &(_, control) in &self.controls.axes {
            updates[count].control = control;
            count += 1;
        }
        for &(_, control) in &self.controls.buttons {
            updates[count].control = control;
            count += 1;
        }
        runtime.set_controls(&updates[..count])
    }

    pub(super) fn poll(&mut self, runtime: &mut GameRuntime, focused: bool) -> Result<()> {
        if self.active.is_none() {
            self.active = self.gilrs.gamepads().next().map(|(id, _)| id);
        }
        for _ in 0..MAX_EVENTS_PER_FRAME {
            let Some(event) = self.gilrs.next_event() else {
                break;
            };
            if Some(event.id) == self.active && matches!(event.event, EventType::Disconnected) {
                self.clear(runtime)?;
                self.active = None;
                continue;
            }
            if self.active.is_none() && matches!(event.event, EventType::Connected) {
                self.active = Some(event.id);
            }
            if !focused || Some(event.id) != self.active {
                continue;
            }
            // Preserve transient digital presses between fixed samples.
            let (button, value) = match event.event {
                EventType::ButtonPressed(button, _) => (button, 1.0),
                EventType::ButtonReleased(button, _) => (button, 0.0),
                _ => continue,
            };
            if let Some(&(_, slot)) = self
                .controls
                .buttons
                .iter()
                .find(|&&(mapped, _)| mapped == button)
            {
                runtime.set_control(slot, value)?;
            }
        }
        if !focused {
            return self.clear(runtime);
        }
        if self
            .active
            .is_some_and(|id| self.gilrs.connected_gamepad(id).is_none())
        {
            self.clear(runtime)?;
            self.active = None;
        }
        if self.active.is_none() {
            self.active = self.gilrs.gamepads().next().map(|(id, _)| id);
        }
        let Some(gamepad) = self.active.and_then(|id| self.gilrs.connected_gamepad(id)) else {
            return self.clear(runtime);
        };
        let mut updates = [ControlValue {
            control: 0,
            value: 0.0,
        }; MAX_CONTROLS];
        let mut count = 0;
        for &(axis, control) in &self.controls.axes {
            updates[count] = ControlValue {
                control,
                value: normalize(gamepad.value(axis), self.controls.dead_zone),
            };
            count += 1;
        }
        for &(button, control) in &self.controls.buttons {
            updates[count] = ControlValue {
                control,
                value: f32::from(u8::from(gamepad.is_pressed(button))),
            };
            count += 1;
        }
        runtime.set_controls(&updates[..count])
    }
}

/// The gilrs control of a gamepad name (`axiom_input::keys::PAD_NAMES`).
enum PadControl {
    Button(Button),
    Axis(Axis),
}

fn pad_control(name: &str) -> Option<PadControl> {
    use PadControl::{Axis as A, Button as B};
    Some(match name {
        "PadSouth" => B(Button::South),
        "PadEast" => B(Button::East),
        "PadWest" => B(Button::West),
        "PadNorth" => B(Button::North),
        "PadLB" => B(Button::LeftTrigger),
        "PadRB" => B(Button::RightTrigger),
        "PadLT" => B(Button::LeftTrigger2),
        "PadRT" => B(Button::RightTrigger2),
        "PadSelect" => B(Button::Select),
        "PadStart" => B(Button::Start),
        "PadLStick" => B(Button::LeftThumb),
        "PadRStick" => B(Button::RightThumb),
        "PadUp" => B(Button::DPadUp),
        "PadDown" => B(Button::DPadDown),
        "PadLeft" => B(Button::DPadLeft),
        "PadRight" => B(Button::DPadRight),
        "PadLeftX" => A(Axis::LeftStickX),
        "PadLeftY" => A(Axis::LeftStickY),
        "PadRightX" => A(Axis::RightStickX),
        "PadRightY" => A(Axis::RightStickY),
        _ => return None,
    })
}

/// Up to four gamepads, each its own input device (1–4) in connection
/// order, mapped onto the project's gamepad controls (`PadSouth`, …).
/// Player Inputs pair with one of them; scripts without one read them all.
pub struct GamepadDevices {
    gilrs: Pads,
    buttons: Vec<(Button, u16)>,
    axes: Vec<(Axis, u16)>,
    devices: [Option<GamepadId>; crate::players::MAX_DEVICES - 1],
    dead_zone: f32,
}

impl GamepadDevices {
    /// Gamepads for the gamepad controls among `slots` (a compiled
    /// input's slot names); `None` when no action uses a gamepad.
    pub fn new(slots: &[String]) -> Result<Option<Self>> {
        let mut buttons = Vec::new();
        let mut axes = Vec::new();
        for (slot, name) in slots.iter().enumerate() {
            let slot = u16::try_from(slot).map_err(|_| Error("too many input controls".into()))?;
            match pad_control(name) {
                Some(PadControl::Button(button)) => buttons.push((button, slot)),
                Some(PadControl::Axis(axis)) => axes.push((axis, slot)),
                None => {}
            }
        }
        if buttons.is_empty() && axes.is_empty() {
            return Ok(None);
        }
        let gilrs = Pads::open()?;
        let mut pads = Self {
            gilrs,
            buttons,
            axes,
            devices: [None; crate::players::MAX_DEVICES - 1],
            dead_zone: 0.15,
        };
        let connected: Vec<GamepadId> = pads.gilrs.gamepads().map(|(id, _)| id).collect();
        for id in connected {
            pads.attach(id);
        }
        Ok(Some(pads))
    }

    fn attach(&mut self, id: GamepadId) -> Option<usize> {
        if let Some(index) = self.devices.iter().position(|device| *device == Some(id)) {
            return Some(index + 1);
        }
        let index = self.devices.iter().position(Option::is_none)?;
        self.devices[index] = Some(id);
        Some(index + 1)
    }

    /// Gamepads now connected: their device numbers.
    pub fn connected(&self) -> Vec<usize> {
        self.devices
            .iter()
            .enumerate()
            .filter(|(_, id)| id.is_some())
            .map(|(index, _)| index + 1)
            .collect()
    }

    fn zero(&self) -> Vec<ControlValue> {
        self.buttons
            .iter()
            .map(|&(_, control)| control)
            .chain(self.axes.iter().map(|&(_, control)| control))
            .map(|control| ControlValue {
                control,
                value: 0.0,
            })
            .collect()
    }

    /// Read every gamepad into its device (all released when unfocused).
    pub fn poll(&mut self, runtime: &mut GameRuntime, focused: bool) -> Result<()> {
        for _ in 0..MAX_EVENTS_PER_FRAME {
            let Some(event) = self.gilrs.next_event() else {
                break;
            };
            match event.event {
                EventType::Connected => {
                    if let Some(device) = self.attach(event.id) {
                        runtime.set_device_connected(device, true);
                    }
                }
                EventType::Disconnected => {
                    if let Some(index) = self.devices.iter().position(|id| *id == Some(event.id)) {
                        runtime.set_device_controls(index + 1, &self.zero())?;
                        runtime.set_device_connected(index + 1, false);
                        self.devices[index] = None;
                    }
                }
                // A tap shorter than a frame still reaches the next sample.
                EventType::ButtonPressed(button, _) | EventType::ButtonReleased(button, _)
                    if focused =>
                {
                    let Some(device) = self.attach(event.id) else {
                        continue;
                    };
                    let value = f32::from(u8::from(matches!(
                        event.event,
                        EventType::ButtonPressed(..)
                    )));
                    if let Some(&(_, control)) =
                        self.buttons.iter().find(|&&(mapped, _)| mapped == button)
                    {
                        runtime.set_device_controls(device, &[ControlValue { control, value }])?;
                    }
                }
                _ => {}
            }
        }
        for (index, id) in self.devices.iter().enumerate() {
            let Some(id) = *id else { continue };
            let updates = match self.gilrs.connected_gamepad(id) {
                Some(gamepad) if focused => self
                    .axes
                    .iter()
                    .map(|&(axis, control)| ControlValue {
                        control,
                        value: normalize(gamepad.value(axis), self.dead_zone),
                    })
                    .chain(self.buttons.iter().map(|&(button, control)| ControlValue {
                        control,
                        value: f32::from(u8::from(gamepad.is_pressed(button))),
                    }))
                    .collect(),
                _ => self.zero(),
            };
            runtime.set_device_controls(index + 1, &updates)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::gamepad_movement_map;
    use axiom_input::InputState;

    #[test]
    fn every_pad_name_has_a_control() {
        for name in axiom_input::keys::PAD_NAMES {
            assert!(pad_control(name).is_some(), "{name}");
        }
        assert!(pad_control("Space").is_none());
    }

    /// Every start of a game takes the gamepads the one before had.
    #[cfg(target_os = "linux")]
    #[test]
    fn games_one_after_another_open_the_gamepads_once() {
        let threads = || {
            let all = std::fs::read_dir("/proc/self/task").unwrap().flatten();
            let names = all.filter_map(|own| std::fs::read_to_string(own.path().join("comm")).ok());
            names.filter(|name| name.contains("gilrs")).count()
        };
        let slots = ["PadSouth".to_owned()];
        if GamepadDevices::new(&slots).is_err() {
            eprintln!("no gamepads here; skipped");
            return;
        }
        let before = threads();
        for _ in 0..10 {
            assert!(GamepadDevices::new(&slots).unwrap().is_some());
        }
        // Other tests may have opened theirs meanwhile, but not ten.
        assert!(threads() < before + 5, "{before} {}", threads());
        assert!(GamepadDevices::new(&["Space".to_owned()])
            .unwrap()
            .is_none());
    }

    #[test]
    fn validates_unique_slots_and_signed_dead_zone_without_device() {
        let mut controls = GamepadControls::default();
        controls.validate(&DesktopControls::default()).unwrap();
        controls.axes[0].1 = 0;
        assert!(controls.validate(&DesktopControls::default()).is_err());
        controls.axes[0].1 = 4;
        controls.buttons[0].1 = 4;
        assert!(controls.validate(&DesktopControls::default()).is_err());
        assert_eq!(normalize(0.1, 0.15), 0.0);
        assert_eq!(normalize(-1.0, 0.15), -1.0);
        assert_eq!(normalize(f32::NAN, 0.15), 0.0);
        let mut input = InputState::new(gamepad_movement_map()).unwrap();
        input.set_control(4, normalize(0.5, 0.15)).unwrap();
        input.set_control(5, 1.0).unwrap();
        input.sample().unwrap();
        assert!((input.action("move_x").unwrap().value - 0.35 / 0.85).abs() < 1e-6);
        assert_eq!(input.action("move_z").unwrap().value, -1.0);
    }
}
