//! Optional physical controller input, outside the fixed simulation loop.
use super::{reserve, DesktopControls};
use crate::runtime::GameRuntime;
use axiom_core::{Error, Result};
use axiom_input::{ControlValue, MAX_CONTROLS};
use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};

const MAX_EVENTS_PER_FRAME: usize = 256;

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
    gilrs: Gilrs,
    controls: GamepadControls,
    active: Option<GamepadId>,
}

impl GamepadInput {
    pub(super) fn new(controls: GamepadControls, desktop: &DesktopControls) -> Result<Self> {
        controls.validate(desktop)?;
        let gilrs = Gilrs::new().map_err(|error| Error(error.to_string()))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::gamepad_movement_map;
    use axiom_input::InputState;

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
