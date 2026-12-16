//! Portable names of keyboard keys and mouse buttons used by project input
//! settings. Hosts map them onto their own key codes; Escape is reserved for
//! leaving the game and is not bindable.

/// Every bindable control name, in display order.
pub const KEY_NAMES: [&str; 54] = [
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "0",
    "1",
    "2",
    "3",
    "4",
    "5",
    "6",
    "7",
    "8",
    "9",
    "Space",
    "Enter",
    "Tab",
    "Backspace",
    "Shift",
    "Ctrl",
    "Alt",
    "Up",
    "Down",
    "Left",
    "Right",
    "F1",
    "F2",
    "F3",
    "F4",
    "MouseLeft",
    "MouseRight",
    "MouseMiddle",
];

pub fn is_key_name(name: &str) -> bool {
    KEY_NAMES.contains(&name)
}

/// Gamepad buttons and stick axes. Each gamepad is its own device, so a
/// Player Input paired with one gamepad reads only it. Sticks give -1…1
/// (X right, Y up): bind them as positive keys of an axis, or as negative
/// keys to flip them (`move_z` takes `PadLeftY` as negative: up is forward).
pub const PAD_NAMES: [&str; 20] = [
    "PadSouth",
    "PadEast",
    "PadWest",
    "PadNorth",
    "PadLB",
    "PadRB",
    "PadLT",
    "PadRT",
    "PadSelect",
    "PadStart",
    "PadLStick",
    "PadRStick",
    "PadUp",
    "PadDown",
    "PadLeft",
    "PadRight",
    "PadLeftX",
    "PadLeftY",
    "PadRightX",
    "PadRightY",
];

pub fn is_pad_name(name: &str) -> bool {
    PAD_NAMES.contains(&name)
}

/// A keyboard key, mouse button or gamepad control.
pub fn is_control_name(name: &str) -> bool {
    is_key_name(name) || is_pad_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let unique: std::collections::BTreeSet<_> = KEY_NAMES.iter().collect();
        assert_eq!(unique.len(), KEY_NAMES.len());
        assert!(is_key_name("Space") && !is_key_name("Escape"));
        assert!(is_control_name("PadSouth") && !is_key_name("PadSouth"));
        assert!(!KEY_NAMES.iter().any(|key| is_pad_name(key)));
    }
}
