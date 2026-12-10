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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let unique: std::collections::BTreeSet<_> = KEY_NAMES.iter().collect();
        assert_eq!(unique.len(), KEY_NAMES.len());
        assert!(is_key_name("Space") && !is_key_name("Escape"));
    }
}
