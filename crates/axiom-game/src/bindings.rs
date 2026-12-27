//! Keys the player chooses while the game runs (`ctx.set_bindings`): which
//! controls do each action of the input settings, listening for the next key
//! and what is held back from the game meanwhile. The choice is kept with
//! the others of the application ([`crate::app::AppChoices`]).
use crate::app::AppChoices;
use crate::events::PointerInput;
use crate::players::MAX_DEVICES;
use crate::script_math::{fail, Outcome};
use axiom_input::keys::{is_control_name, is_stick_name};
use axiom_input::{ActionMap, Binding, ControlValue, InputState, MAX_BINDINGS, MAX_CONTROLS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Controls of one action, by the names of the input settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyChoice {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub minus: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plus: Vec<String>,
}

impl KeyChoice {
    /// Why an action cannot have these controls.
    pub(crate) fn check(&self) -> std::result::Result<(), String> {
        let all = || self.minus.iter().chain(&self.plus);
        if let Some(name) = all().find(|name| !is_control_name(name)) {
            return Err(format!("there is no key {name}"));
        }
        let mut seen = BTreeSet::new();
        if let Some(name) = all().find(|name| !seen.insert(*name)) {
            return Err(format!("the key {name} is given twice"));
        }
        if seen.len() > MAX_BINDINGS {
            return Err(format!(
                "an action has at most {MAX_BINDINGS} keys, not {}",
                seen.len()
            ));
        }
        Ok(())
    }
}

/// Which mouse buttons events and `ctx.mouse_down` know.
const MOUSE: [&str; 3] = ["MouseLeft", "MouseRight", "MouseMiddle"];

struct Listening {
    /// The object whose script is told.
    node: u32,
    /// Seconds until it is given up.
    left: f64,
    sticks: bool,
}

/// The controls of a game that was started with the input settings of its
/// project.
pub(crate) struct Bindings {
    /// The name of each control.
    names: Vec<String>,
    project: ActionMap,
    map: ActionMap,
    /// The actions do not have `map` yet.
    changed: bool,
    /// Menus: the actions as the project has them, whatever the player
    /// chose, so that no choice locks anybody out of one.
    menu: InputState,
    menu_tick: Option<u64>,
    /// What each device really holds.
    held: Vec<[f32; MAX_CONTROLS]>,
    /// Held back from the game until they are let go.
    muted: BTreeSet<(usize, u16)>,
    muted_buttons: [bool; 3],
    /// Lines of the wheel that did not make a press yet.
    wheel: f32,
    listening: Option<Listening>,
    heard: Option<(u32, Option<String>)>,
}

impl Bindings {
    pub fn new(names: Vec<String>, project: ActionMap) -> axiom_core::Result<Self> {
        Ok(Self {
            names,
            menu: InputState::new(project.clone())?,
            menu_tick: None,
            map: project.clone(),
            project,
            changed: false,
            held: vec![[0.0; MAX_CONTROLS]; MAX_DEVICES],
            muted: BTreeSet::new(),
            muted_buttons: [false; 3],
            wheel: 0.0,
            listening: None,
            heard: None,
        })
    }

    pub fn control(&self, name: &str) -> Option<u16> {
        let place = self.names.iter().position(|own| own == name)?;
        u16::try_from(place).ok()
    }

    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.map.actions.iter().map(|action| action.name.as_str())
    }

    fn of(&self, map: &ActionMap, action: &str) -> Option<KeyChoice> {
        let action = map.actions.iter().find(|own| own.name == action)?;
        let side = |plus: bool| {
            let bindings = action.bindings.iter();
            let bindings = bindings.filter(|binding| (binding.scale > 0.0) == plus);
            let name = |binding: &Binding| self.names.get(usize::from(binding.control)).cloned();
            bindings.filter_map(name).collect()
        };
        Some(KeyChoice {
            minus: side(false),
            plus: side(true),
        })
    }

    /// The controls of an action now; None: there is no such action.
    pub fn now(&self, action: &str) -> Option<KeyChoice> {
        self.of(&self.map, action)
    }

    /// Actions that a control does.
    pub fn users(&self, name: &str) -> Vec<&str> {
        let Some(control) = self.control(name) else {
            return Vec::new();
        };
        let actions = self.map.actions.iter();
        let uses =
            actions.filter(|action| action.bindings.iter().any(|own| own.control == control));
        uses.map(|action| action.name.as_str()).collect()
    }

    /// Put what the player chose over the bindings of the project.
    pub fn choose(&mut self, chosen: &AppChoices) {
        let mut map = self.project.clone();
        for action in &mut map.actions {
            let Some(choice) = chosen.bindings.get(&action.name) else {
                continue;
            };
            let side = |names: &[String], scale: f32| -> Vec<Binding> {
                let controls = names.iter().filter_map(|name| self.control(name));
                controls.map(|control| Binding { control, scale }).collect()
            };
            action.bindings = side(&choice.minus, -1.0);
            action.bindings.extend(side(&choice.plus, 1.0));
        }
        self.changed |= map != self.map;
        self.map = map;
    }

    /// Another map for the actions, once.
    pub fn take_map(&mut self) -> Option<ActionMap> {
        std::mem::take(&mut self.changed).then(|| self.map.clone())
    }

    pub fn set(
        &mut self,
        chosen: &mut AppChoices,
        action: &str,
        minus: Option<Vec<String>>,
        plus: Option<Vec<String>>,
    ) -> Outcome<()> {
        let Some(mut choice) = self.now(action) else {
            return fail(format!(
                "there is no action {action}; the project has {}",
                self.actions().collect::<Vec<_>>().join(", ")
            ));
        };
        let known = |name: String| match is_control_name(&name) {
            true => name,
            false => crate::stage::key_name(&name),
        };
        let known = |names: Vec<String>| names.into_iter().map(known).collect();
        choice.minus = minus.map_or(choice.minus, known);
        choice.plus = plus.map_or(choice.plus, known);
        if let Err(error) = choice.check() {
            return fail(format!("the action {action}: {error}"));
        }
        if self.of(&self.project, action).as_ref() == Some(&choice) {
            chosen.bindings.remove(action);
        } else {
            chosen.bindings.insert(action.to_owned(), choice);
        }
        self.choose(chosen);
        Ok(())
    }

    /// The bindings of the project again, of one action or of all.
    pub fn reset(&mut self, chosen: &mut AppChoices, action: Option<&str>) -> Outcome<()> {
        match action {
            Some(action) if self.now(action).is_none() => {
                return fail(format!("there is no action {action}"));
            }
            Some(action) => drop(chosen.bindings.remove(action)),
            None => chosen.bindings.clear(),
        }
        self.choose(chosen);
        Ok(())
    }

    /// Tell `node` which key is pressed next; whoever listened before hears
    /// that it is over.
    pub fn listen(&mut self, node: u32, seconds: f64, sticks: bool) {
        self.end(None);
        self.listening = Some(Listening {
            node,
            left: seconds,
            sticks,
        });
        self.wheel = 0.0;
    }

    pub fn is_listening(&self) -> bool {
        self.listening.is_some()
    }

    pub fn end(&mut self, name: Option<String>) {
        if let Some(listening) = self.listening.take() {
            self.heard = Some((listening.node, name));
        }
    }

    /// Time goes on, also while the game stands still.
    pub fn pass_time(&mut self, seconds: f64) {
        let over = self.listening.as_mut().is_some_and(|listening| {
            listening.left -= seconds;
            listening.left <= 0.0
        });
        if over {
            self.end(None);
        }
    }

    pub fn take_heard(&mut self) -> Option<(u32, Option<String>)> {
        self.heard.take()
    }

    /// What of the controls of a device the game gets.
    pub fn filter(&mut self, device: usize, values: &[ControlValue]) -> Vec<ControlValue> {
        let mut out = values.to_vec();
        for value in &mut out {
            let place = usize::from(value.control);
            let held = self.held.get_mut(device).and_then(|own| own.get_mut(place));
            let Some(held) = held else {
                continue;
            };
            let before = std::mem::replace(held, value.value);
            let key = (device, value.control);
            if value.value == 0.0 {
                self.muted.remove(&key);
                continue;
            }
            if let Some(listening) = &self.listening {
                if before == 0.0 {
                    self.muted.insert(key);
                }
                let name = self.names.get(place).cloned().unwrap_or_default();
                let pressed = value.value.abs() >= 0.5 && before.abs() < 0.5;
                if pressed && (listening.sticks || !is_stick_name(&name)) {
                    if let Some(button) = MOUSE.iter().position(|own| *own == name) {
                        self.muted_buttons[button] = true;
                    }
                    self.end(Some(name));
                }
            }
            if self.muted.contains(&key) {
                value.value = 0.0;
            }
        }
        out
    }

    /// What of the pointer the game gets, after `before`.
    pub fn filter_pointer(&mut self, pointer: &mut PointerInput, before: [bool; 3]) {
        for button in 0..3 {
            let pressed = pointer.pressed[button] || pointer.buttons[button] && !before[button];
            self.muted_buttons[button] |= pressed && self.is_listening();
            if self.muted_buttons[button] {
                self.muted_buttons[button] = pointer.buttons[button];
                pointer.buttons[button] = false;
                pointer.pressed[button] = false;
                pointer.released[button] = false;
            }
        }
        if self.is_listening() {
            pointer.scroll = 0.0;
        }
    }

    /// The control of a turn of the wheel by so many lines, when it is one.
    pub fn turn_wheel(&mut self, lines: f32) -> Option<u16> {
        if !lines.is_finite() || lines == 0.0 {
            return None;
        }
        if self.wheel * lines < 0.0 {
            self.wheel = 0.0;
        }
        self.wheel += lines;
        // Touchpads turn it by small parts.
        if self.wheel.abs() < 0.99 {
            return None;
        }
        let name = if self.wheel > 0.0 {
            "WheelUp"
        } else {
            "WheelDown"
        };
        self.wheel = 0.0;
        self.control(name)
    }

    pub fn feed_menu(&mut self, values: &[ControlValue]) -> axiom_core::Result<()> {
        self.menu.set_controls(values)
    }

    /// Menus see a new tick of the input.
    pub fn sample_menu(&mut self, tick: u64) -> axiom_core::Result<()> {
        if self.menu_tick.replace(tick) != Some(tick) {
            self.menu.sample()?;
        }
        Ok(())
    }

    pub fn menu(&self) -> &InputState {
        &self.menu
    }

    /// Nothing is held any more (the window lost the focus); listening ends.
    pub fn clear(&mut self) {
        self.held.iter_mut().for_each(|held| held.fill(0.0));
        self.muted.clear();
        self.muted_buttons = [false; 3];
        self.menu.clear_controls();
        self.end(None);
    }

    /// The game starts again.
    pub fn restart(&mut self) {
        self.clear();
        self.menu.reset_controls();
        self.heard = None;
    }
}
