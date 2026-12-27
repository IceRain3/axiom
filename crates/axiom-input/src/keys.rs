//! Portable names of keyboard keys and mouse buttons used by project input
//! settings. Hosts map them onto their own key codes; Escape is reserved for
//! leaving the game and is not bindable.

/// Every bindable control name, in display order.
pub const KEY_NAMES: [&str; 97] = [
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
    "F5",
    "F6",
    "F7",
    "F8",
    "F9",
    "F10",
    "F11",
    "F12",
    "MouseLeft",
    "MouseRight",
    "MouseMiddle",
    "Mouse4",
    "Mouse5",
    "WheelUp",
    "WheelDown",
    "`",
    "-",
    "=",
    "[",
    "]",
    "\\",
    ";",
    "'",
    ",",
    ".",
    "/",
    "CapsLock",
    "RightShift",
    "RightCtrl",
    "RightAlt",
    "Numpad0",
    "Numpad1",
    "Numpad2",
    "Numpad3",
    "Numpad4",
    "Numpad5",
    "Numpad6",
    "Numpad7",
    "Numpad8",
    "Numpad9",
    "NumpadAdd",
    "NumpadSubtract",
    "NumpadMultiply",
    "NumpadDivide",
    "NumpadDecimal",
    "NumpadEnter",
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

/// Every control there is: a game reads all of them, so that the player may
/// choose any.
pub fn control_names() -> impl Iterator<Item = &'static str> {
    KEY_NAMES.into_iter().chain(PAD_NAMES)
}

/// A stick of a gamepad: it goes both ways, unlike a key.
pub fn is_stick_name(name: &str) -> bool {
    name.starts_with("Pad") && name.ends_with(['X', 'Y'])
}

/// What a control is called on the screen, in Russian or English. Letters,
/// digits and signs are called as they are.
pub fn title(name: &str, russian: bool) -> String {
    let (ru, en) = match name {
        "Space" => ("Пробел", "Space"),
        "Up" => ("Стрелка вверх", "Up Arrow"),
        "Down" => ("Стрелка вниз", "Down Arrow"),
        "Left" => ("Стрелка влево", "Left Arrow"),
        "Right" => ("Стрелка вправо", "Right Arrow"),
        "CapsLock" => ("Caps Lock", "Caps Lock"),
        "RightShift" => ("Правый Shift", "Right Shift"),
        "RightCtrl" => ("Правый Ctrl", "Right Ctrl"),
        "RightAlt" => ("Правый Alt", "Right Alt"),
        "MouseLeft" => ("Левая кнопка мыши", "Left Mouse Button"),
        "MouseRight" => ("Правая кнопка мыши", "Right Mouse Button"),
        "MouseMiddle" => ("Средняя кнопка мыши", "Middle Mouse Button"),
        "Mouse4" => ("Кнопка мыши 4", "Mouse Button 4"),
        "Mouse5" => ("Кнопка мыши 5", "Mouse Button 5"),
        "WheelUp" => ("Колесо вверх", "Wheel Up"),
        "WheelDown" => ("Колесо вниз", "Wheel Down"),
        "NumpadAdd" => ("Цифровой блок +", "Numpad +"),
        "NumpadSubtract" => ("Цифровой блок -", "Numpad -"),
        "NumpadMultiply" => ("Цифровой блок *", "Numpad *"),
        "NumpadDivide" => ("Цифровой блок /", "Numpad /"),
        "NumpadDecimal" => ("Цифровой блок .", "Numpad ."),
        "NumpadEnter" => ("Цифровой блок Enter", "Numpad Enter"),
        "PadSouth" => ("Геймпад: нижняя кнопка", "Gamepad South"),
        "PadEast" => ("Геймпад: правая кнопка", "Gamepad East"),
        "PadWest" => ("Геймпад: левая кнопка", "Gamepad West"),
        "PadNorth" => ("Геймпад: верхняя кнопка", "Gamepad North"),
        "PadLB" => ("Геймпад: левый бампер", "Gamepad LB"),
        "PadRB" => ("Геймпад: правый бампер", "Gamepad RB"),
        "PadLT" => ("Геймпад: левый курок", "Gamepad LT"),
        "PadRT" => ("Геймпад: правый курок", "Gamepad RT"),
        "PadSelect" => ("Геймпад: Select", "Gamepad Select"),
        "PadStart" => ("Геймпад: Start", "Gamepad Start"),
        "PadLStick" => ("Геймпад: нажатие левого стика", "Gamepad Left Stick Press"),
        "PadRStick" => (
            "Геймпад: нажатие правого стика",
            "Gamepad Right Stick Press",
        ),
        "PadUp" => ("Геймпад: крестовина вверх", "Gamepad D-Pad Up"),
        "PadDown" => ("Геймпад: крестовина вниз", "Gamepad D-Pad Down"),
        "PadLeft" => ("Геймпад: крестовина влево", "Gamepad D-Pad Left"),
        "PadRight" => ("Геймпад: крестовина вправо", "Gamepad D-Pad Right"),
        "PadLeftX" => ("Геймпад: левый стик вбок", "Gamepad Left Stick X"),
        "PadLeftY" => ("Геймпад: левый стик вверх-вниз", "Gamepad Left Stick Y"),
        "PadRightX" => ("Геймпад: правый стик вбок", "Gamepad Right Stick X"),
        "PadRightY" => ("Геймпад: правый стик вверх-вниз", "Gamepad Right Stick Y"),
        _ => {
            return match name.strip_prefix("Numpad") {
                Some(digit) if russian => format!("Цифровой блок {digit}"),
                Some(digit) => format!("Numpad {digit}"),
                None => name.to_owned(),
            }
        }
    };
    if russian { ru } else { en }.to_owned()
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
        assert!(control_names().count() <= crate::MAX_CONTROLS);
        assert_eq!(
            control_names().filter(|name| is_stick_name(name)).count(),
            4
        );
    }

    #[test]
    fn every_control_has_a_title_of_its_own() {
        for russian in [true, false] {
            let titles: std::collections::BTreeSet<_> =
                control_names().map(|name| title(name, russian)).collect();
            assert_eq!(titles.len(), control_names().count());
        }
        assert_eq!(title("Numpad7", true), "Цифровой блок 7");
        assert_eq!(title("Space", false), "Space");
    }
}
