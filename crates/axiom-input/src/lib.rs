//! Device-independent, explicitly sampled action input.
#![forbid(unsafe_code)]

mod commands;
pub mod keys;
pub use commands::InputPlugin;

use axiom_core::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_CONTROLS: usize = 256;
pub const MAX_ACTIONS: usize = 64;
pub const MAX_BINDINGS: usize = 8;
pub const ACTIVE_THRESHOLD: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// Host-defined control ID (keyboard, mouse, gamepad or injected input).
    pub control: u16,
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub name: String,
    /// None: nothing does it now.
    pub bindings: Vec<Binding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionMap {
    pub version: u32,
    pub actions: Vec<Action>,
}

impl Default for ActionMap {
    fn default() -> Self {
        Self {
            version: 1,
            actions: Vec::new(),
        }
    }
}

impl ActionMap {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 || self.actions.len() > MAX_ACTIONS {
            return Err(Error("invalid input map version or action limit".into()));
        }
        let mut names = BTreeSet::new();
        for action in &self.actions {
            if action.name.is_empty()
                || action.name.len() > 64
                || !action
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || !names.insert(&action.name)
                || action.bindings.len() > MAX_BINDINGS
            {
                return Err(Error("invalid or duplicate input action".into()));
            }
            let mut used = [false; MAX_CONTROLS];
            for binding in &action.bindings {
                let index = usize::from(binding.control);
                if index >= MAX_CONTROLS
                    || used[index]
                    || !(-1.0..=1.0).contains(&binding.scale)
                    || binding.scale == 0.0
                {
                    return Err(Error("invalid or duplicate action binding".into()));
                }
                used[index] = true;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlValue {
    pub control: u16,
    pub value: f32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct ActionValue {
    pub value: f32,
    pub active: bool,
    pub pressed: bool,
    pub released: bool,
}

/// Raw controls and threshold transitions are staged independently of sampled
/// actions. A host invokes sample once per simulation tick. Staging and sampling
/// allocate no memory after map construction.
#[derive(Clone)]
pub struct InputState {
    map: ActionMap,
    controls: [f32; MAX_CONTROLS],
    actions: Vec<ActionValue>,
    staged: Vec<ActionValue>,
    /// The same from frame to frame.
    frame: Vec<ActionValue>,
    frame_staged: Vec<ActionValue>,
    tick: u64,
}

impl Default for InputState {
    fn default() -> Self {
        Self::new(ActionMap::default()).expect("valid empty map")
    }
}

impl InputState {
    pub fn new(map: ActionMap) -> Result<Self> {
        map.validate()?;
        let actions = vec![ActionValue::default(); map.actions.len()];
        Ok(Self {
            map,
            controls: [0.0; MAX_CONTROLS],
            staged: actions.clone(),
            frame: actions.clone(),
            frame_staged: actions.clone(),
            actions,
            tick: 0,
        })
    }

    /// Rebinding starts a new input epoch, clearing raw values and tick edges.
    pub fn replace_map(&mut self, map: ActionMap) -> Result<()> {
        *self = Self::new(map)?;
        Ok(())
    }

    /// Other bindings for the same actions while a game goes on: what is held
    /// stays held, and an action whose key is down already is not pressed by
    /// that.
    pub fn rebind(&mut self, map: ActionMap) -> Result<()> {
        map.validate()?;
        let old = std::mem::replace(&mut self.map, map);
        let take = |values: &[ActionValue]| -> Vec<ActionValue> {
            let actions = self.map.actions.iter();
            let place = |name: &String| old.actions.iter().position(|own| own.name == *name);
            let known = actions.map(|action| Some(values[place(&action.name)?]));
            known.map(Option::unwrap_or_default).collect()
        };
        self.actions = take(&self.actions);
        self.staged = take(&self.staged);
        self.frame = take(&self.frame);
        self.frame_staged = take(&self.frame_staged);
        for (at, action) in self.map.actions.iter().enumerate() {
            let (value, active) = Self::value(&self.controls, action);
            for staged in [&mut self.staged[at], &mut self.frame_staged[at]] {
                staged.released |= staged.active && !active;
                (staged.value, staged.active) = (value, active);
            }
        }
        Ok(())
    }

    pub fn map(&self) -> &ActionMap {
        &self.map
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn control(&self, control: u16) -> Result<f32> {
        self.controls
            .get(usize::from(control))
            .copied()
            .ok_or_else(|| Error("unknown control ID".into()))
    }

    pub fn set_control(&mut self, control: u16, value: f32) -> Result<()> {
        self.set_controls(&[ControlValue { control, value }])
    }

    /// Validate every update before changing any staged control.
    pub fn set_controls(&mut self, updates: &[ControlValue]) -> Result<()> {
        if updates.len() > MAX_CONTROLS {
            return Err(Error("too many control updates".into()));
        }
        let mut used = [false; MAX_CONTROLS];
        for update in updates {
            let index = usize::from(update.control);
            if index >= MAX_CONTROLS || used[index] || !(-1.0..=1.0).contains(&update.value) {
                return Err(Error("invalid or duplicate control update".into()));
            }
            used[index] = true;
        }
        for update in updates {
            self.controls[usize::from(update.control)] = update.value;
        }
        self.refresh_staged();
        Ok(())
    }

    /// For focus loss or disconnect. Releases appear on the next sample.
    pub fn clear_controls(&mut self) {
        self.controls.fill(0.0);
        self.refresh_staged();
    }

    /// Reset at a host boundary without delivering old edges to the next tick.
    /// The input tick remains monotonic and bindings remain unchanged.
    pub fn reset_controls(&mut self) {
        self.controls.fill(0.0);
        self.actions.fill(ActionValue::default());
        self.staged.fill(ActionValue::default());
        self.frame.fill(ActionValue::default());
        self.frame_staged.fill(ActionValue::default());
    }

    fn value(controls: &[f32; MAX_CONTROLS], action: &Action) -> (f32, bool) {
        let bindings = action.bindings.iter();
        let value = bindings
            .map(|binding| controls[usize::from(binding.control)] * binding.scale)
            .sum::<f32>()
            .clamp(-1.0, 1.0);
        (value, value.abs() >= ACTIVE_THRESHOLD)
    }

    fn refresh_staged(&mut self) {
        let staged = self.staged.iter_mut().zip(&mut self.frame_staged);
        for (action, (tick, frame)) in self.map.actions.iter().zip(staged) {
            let (value, active) = Self::value(&self.controls, action);
            for previous in [tick, frame] {
                *previous = ActionValue {
                    value,
                    active,
                    pressed: previous.pressed || (active && !previous.active),
                    released: previous.released || (!active && previous.active),
                };
            }
        }
    }

    /// Publish the final staged value and any threshold edges since the last
    /// sample. A short tap can report both pressed and released in one tick.
    pub fn sample(&mut self) -> Result<()> {
        let tick = self
            .tick
            .checked_add(1)
            .ok_or_else(|| Error("input tick exhausted".into()))?;
        for (action, staged) in self.actions.iter_mut().zip(&mut self.staged) {
            *action = *staged;
            staged.pressed = false;
            staged.released = false;
        }
        self.tick = tick;
        Ok(())
    }

    /// Publish what happened since the last frame, for [`Self::frame_iter`];
    /// ticks do not notice.
    pub fn sample_frame(&mut self) {
        for (action, staged) in self.frame.iter_mut().zip(&mut self.frame_staged) {
            *action = *staged;
            staged.pressed = false;
            staged.released = false;
        }
    }

    /// The actions as of the last [`Self::sample_frame`].
    pub fn frame_iter(&self) -> impl Iterator<Item = (&str, ActionValue)> + '_ {
        let actions = self.map.actions.iter().zip(self.frame.iter().copied());
        actions.map(|(action, value)| (action.name.as_str(), value))
    }

    pub fn action(&self, name: &str) -> Result<ActionValue> {
        self.iter()
            .find(|(action, _)| *action == name)
            .map(|(_, value)| value)
            .ok_or_else(|| Error(format!("unknown input action: {name}")))
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, ActionValue)> + '_ {
        self.map
            .actions
            .iter()
            .zip(self.actions.iter().copied())
            .map(|(action, value)| (action.name.as_str(), value))
    }

    pub fn active_controls(&self) -> impl Iterator<Item = ControlValue> + '_ {
        self.controls
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, value)| *value != 0.0)
            .map(|(index, value)| ControlValue {
                control: index as u16,
                value,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> ActionMap {
        ActionMap {
            version: 1,
            actions: vec![Action {
                name: "move_x".into(),
                bindings: vec![
                    Binding {
                        control: 0,
                        scale: -1.0,
                    },
                    Binding {
                        control: 1,
                        scale: 1.0,
                    },
                    Binding {
                        control: 2,
                        scale: 1.0,
                    },
                ],
            }],
        }
    }

    #[test]
    fn samples_edges_once_and_clears_on_focus_loss() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(1, 1.0).unwrap();
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
        input.sample().unwrap();
        assert_eq!(
            input.action("move_x").unwrap(),
            ActionValue {
                value: 1.0,
                active: true,
                pressed: true,
                released: false
            }
        );
        input.sample().unwrap();
        assert!(!input.action("move_x").unwrap().pressed);
        input.clear_controls();
        input.sample().unwrap();
        assert!(input.action("move_x").unwrap().released);
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
        assert_eq!(input.tick(), 4);
    }

    #[test]
    fn short_taps_and_atomic_batches_latch_edges_once() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(1, 1.0).unwrap();
        input.set_control(1, 0.0).unwrap();
        input.sample().unwrap();
        assert_eq!(
            input.action("move_x").unwrap(),
            ActionValue {
                value: 0.0,
                active: false,
                pressed: true,
                released: true,
            }
        );
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
        input
            .set_controls(&[
                ControlValue {
                    control: 0,
                    value: 1.0,
                },
                ControlValue {
                    control: 1,
                    value: 1.0,
                },
            ])
            .unwrap();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
        input.set_control(0, 0.0).unwrap();
        input.clear_controls();
        input.reset_controls();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
        assert_eq!(input.tick(), 4);
    }

    #[test]
    fn analog_signed_sum_cancel_clamp_and_threshold() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(2, 0.25).unwrap();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap().value, 0.25);
        assert!(!input.action("move_x").unwrap().active);
        input.set_control(1, 1.0).unwrap();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap().value, 1.0);
        input
            .set_controls(&[
                ControlValue {
                    control: 0,
                    value: 1.0,
                },
                ControlValue {
                    control: 2,
                    value: 0.0,
                },
            ])
            .unwrap();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap().value, 0.0);
        assert!(input.action("move_x").unwrap().released);
        input.set_control(1, 0.0).unwrap();
        input.sample().unwrap();
        assert_eq!(input.action("move_x").unwrap().value, -1.0);
        assert!(input.action("move_x").unwrap().pressed);
    }

    #[test]
    fn rejects_invalid_updates_atomically() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(1, 0.75).unwrap();
        for bad in [
            ControlValue {
                control: 256,
                value: 0.0,
            },
            ControlValue {
                control: 2,
                value: f32::NAN,
            },
            ControlValue {
                control: 1,
                value: 0.0,
            },
        ] {
            assert!(input
                .set_controls(&[
                    ControlValue {
                        control: 1,
                        value: 0.0
                    },
                    bad
                ])
                .is_err());
            assert_eq!(input.control(1).unwrap(), 0.75);
        }
        assert!(input.set_control(0, 1.1).is_err());
        assert!(input.action("missing").is_err());
    }

    #[test]
    fn frames_have_edges_of_their_own() {
        let mut input = InputState::new(map()).unwrap();
        let seen = |input: &InputState| input.frame_iter().next().unwrap().1;
        input.set_control(1, 1.0).unwrap();
        input.sample_frame();
        assert!(seen(&input).pressed && seen(&input).value == 1.0);
        input.sample_frame();
        assert!(!seen(&input).pressed && seen(&input).active);
        // The tick that comes later still has it.
        input.sample().unwrap();
        assert!(input.action("move_x").unwrap().pressed);
        input.set_control(1, 0.0).unwrap();
        input.sample().unwrap();
        input.sample_frame();
        assert!(seen(&input).released);
    }

    #[test]
    fn rebinding_keeps_what_is_held_and_presses_nothing() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(1, 1.0).unwrap();
        input.set_control(7, 1.0).unwrap();
        input.sample().unwrap();
        // The action goes over to a key that is down.
        let mut other = map();
        other.actions[0].bindings = vec![Binding {
            control: 7,
            scale: -1.0,
        }];
        input.rebind(other.clone()).unwrap();
        input.sample().unwrap();
        let now = input.action("move_x").unwrap();
        assert_eq!((now.value, now.pressed, now.released), (-1.0, false, false));
        input.set_control(7, 0.0).unwrap();
        input.sample().unwrap();
        assert!(input.action("move_x").unwrap().released);
        // To none at all: what was held is let go.
        input.set_control(7, 1.0).unwrap();
        input.sample().unwrap();
        other.actions[0].bindings.clear();
        input.rebind(other).unwrap();
        input.sample().unwrap();
        let now = input.action("move_x").unwrap();
        assert!(now.released && now.value == 0.0);
        assert_eq!(input.tick(), 5);
        let mut wrong = map();
        wrong.actions[0].name.clear();
        assert!(input.rebind(wrong).is_err());
        assert!(input.map().actions[0].bindings.is_empty());
    }

    #[test]
    fn map_replacement_is_validated_and_resets_epoch() {
        let mut input = InputState::new(map()).unwrap();
        input.set_control(1, 1.0).unwrap();
        input.sample().unwrap();
        let mut invalid = map();
        invalid.actions[0].bindings.push(Binding {
            control: 1,
            scale: 1.0,
        });
        assert!(input.replace_map(invalid).is_err());
        assert_eq!(input.tick(), 1);
        assert_eq!(input.action("move_x").unwrap().value, 1.0);
        let mut invalid = map();
        invalid.actions.push(invalid.actions[0].clone());
        assert!(input.replace_map(invalid).is_err());
        input.replace_map(map()).unwrap();
        assert_eq!(input.tick(), 0);
        assert_eq!(input.control(1).unwrap(), 0.0);
        assert_eq!(input.action("move_x").unwrap(), ActionValue::default());
    }
}
