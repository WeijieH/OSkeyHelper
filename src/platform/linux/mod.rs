//! The Linux backend: evdev key codes, a uinput virtual device for injecting
//! input, evdev for watching the physical mice, and a KWin helper script over
//! D-Bus for the global hotkey and window focus.

mod desktop;
mod dialog;
mod input;

pub use desktop::connect_desktop;
pub use dialog::pick_file;
pub use input::{open_injector, spawn_mouse_watcher};
// The engine's integration test reads the virtual device back by name.
#[cfg(test)]
pub use input::VIRTUAL_NAME;

use evdev::KeyCode as EvdevKey;

use super::KeyCode;

/// An evdev key as this crate's platform-neutral code.
fn ev(code: EvdevKey) -> KeyCode {
    KeyCode(code.code())
}

/// Modifier name -> the (left) key that is pressed for it.
fn mod_code(name: &str) -> Option<KeyCode> {
    Some(match name {
        "shift" => ev(EvdevKey::KEY_LEFTSHIFT),
        "ctrl" | "control" => ev(EvdevKey::KEY_LEFTCTRL),
        "alt" => ev(EvdevKey::KEY_LEFTALT),
        "super" | "win" => ev(EvdevKey::KEY_LEFTMETA),
        _ => return None,
    })
}

pub fn modifier(name: &str) -> Option<KeyCode> {
    mod_code(name)
}

/// Lower-cased config names (incl. the common X keysym names) -> evdev `KEY_`
/// suffix. Anything else is tried as `KEY_<NAME>`.
fn key_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "escape" => "ESC",
        "return" | "ret" => "ENTER",
        "del" => "DELETE",
        "ins" => "INSERT",
        "pgup" | "prior" | "page_up" => "PAGEUP",
        "pgdn" | "next" | "page_down" => "PAGEDOWN",
        "caps_lock" => "CAPSLOCK",
        "shift_l" | "shift" => "LEFTSHIFT",
        "shift_r" => "RIGHTSHIFT",
        "control_l" | "ctrl" | "control" => "LEFTCTRL",
        "control_r" => "RIGHTCTRL",
        "alt_l" | "alt" => "LEFTALT",
        "alt_r" => "RIGHTALT",
        "super_l" | "super" | "win" => "LEFTMETA",
        "super_r" => "RIGHTMETA",
        "minus" | "-" => "MINUS",
        "equal" | "=" => "EQUAL",
        "bracketleft" | "[" => "LEFTBRACE",
        "bracketright" | "]" => "RIGHTBRACE",
        "semicolon" | ";" => "SEMICOLON",
        "apostrophe" | "'" => "APOSTROPHE",
        "grave" | "`" => "GRAVE",
        "backslash" | "\\" => "BACKSLASH",
        "comma" | "," => "COMMA",
        "period" | "." => "DOT",
        "slash" | "/" => "SLASH",
        _ => return None,
    })
}

pub fn keycode_for(name: &str) -> Result<KeyCode, String> {
    let lower = name.to_lowercase();
    let suffix = key_alias(&lower).map(str::to_string).unwrap_or_else(|| name.to_uppercase().replace("KP_", "KP"));
    format!("KEY_{suffix}").parse::<EvdevKey>().map(ev).map_err(|_| format!("unknown key name {name:?}"))
}

/// The mouse-button names as written in the config.
fn mouse_button_code(name: &str) -> Option<EvdevKey> {
    Some(match name.to_lowercase().as_str() {
        "lmb" | "mouse1" | "leftclick" | "lclick" => EvdevKey::BTN_LEFT,
        "mmb" | "mouse3" | "middleclick" | "mclick" => EvdevKey::BTN_MIDDLE,
        "rmb" | "mouse2" | "rightclick" | "rclick" => EvdevKey::BTN_RIGHT,
        "mouse4" | "back" => EvdevKey::BTN_SIDE,
        "mouse5" | "forward" => EvdevKey::BTN_EXTRA,
        _ => return None,
    })
}

pub fn mouse_button(name: &str) -> Option<KeyCode> {
    mouse_button_code(name).map(ev)
}

/// The codes to listen for when a mouse button is named: some drivers report
/// the side buttons as BTN_FORWARD / BTN_BACK instead of BTN_EXTRA / BTN_SIDE,
/// so listening accepts both.
pub fn mouse_trigger_codes(name: &str) -> Vec<KeyCode> {
    match mouse_button_code(name) {
        Some(EvdevKey::BTN_SIDE) => vec![ev(EvdevKey::BTN_SIDE), ev(EvdevKey::BTN_BACK)],
        Some(EvdevKey::BTN_EXTRA) => vec![ev(EvdevKey::BTN_EXTRA), ev(EvdevKey::BTN_FORWARD)],
        Some(code) => vec![ev(code)],
        None => Vec::new(),
    }
}

pub fn left_mouse_button() -> KeyCode {
    ev(EvdevKey::BTN_LEFT)
}

/// Modifier name as a Qt key-sequence part (for the KWin hotkey).
fn mod_qt(name: &str) -> &'static str {
    match name {
        "shift" => "Shift",
        "ctrl" | "control" => "Ctrl",
        "alt" => "Alt",
        _ => "Meta",
    }
}

/// Hotkey key names that Qt spells differently from the config.
fn qt_key_alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "esc" | "escape" => "Esc",
        "enter" | "ret" | "return" => "Return",
        "del" | "delete" => "Del",
        "ins" | "insert" => "Ins",
        "pgup" | "prior" => "PgUp",
        "pgdn" | "next" => "PgDown",
        "backspace" => "Backspace",
        "space" => "Space",
        "tab" => "Tab",
        _ => return None,
    })
}

/// `ctrl+f9` -> `Ctrl+F9` (a Qt key sequence, as KWin wants it).
pub fn qt_sequence(combo: &str) -> Result<String, String> {
    let (mods, key) = crate::keys::split_combo(combo)?;
    keycode_for(&key)?; // validate
    let lower = key.to_lowercase();
    let qt_key = match qt_key_alias(&lower) {
        Some(k) => k.to_string(),
        None if key.chars().count() <= 3 => key.to_uppercase(),
        None => {
            let mut c = lower.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    };
    let mut parts: Vec<&str> = Vec::new();
    for m in &mods {
        let q = mod_qt(m);
        if !parts.contains(&q) {
            parts.push(q);
        }
    }
    parts.push(&qt_key);
    Ok(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_aliases() {
        assert_eq!(keycode_for("1").unwrap(), ev(EvdevKey::KEY_1));
        assert_eq!(keycode_for("q").unwrap(), ev(EvdevKey::KEY_Q));
        assert_eq!(keycode_for("F9").unwrap(), ev(EvdevKey::KEY_F9));
        assert_eq!(keycode_for("Escape").unwrap(), ev(EvdevKey::KEY_ESC));
        assert_eq!(keycode_for("esc").unwrap(), ev(EvdevKey::KEY_ESC));
        assert_eq!(keycode_for("/").unwrap(), ev(EvdevKey::KEY_SLASH));
        assert_eq!(keycode_for("kp_1").unwrap(), ev(EvdevKey::KEY_KP1));
        assert_eq!(keycode_for("Prior").unwrap(), ev(EvdevKey::KEY_PAGEUP));
        assert!(keycode_for("nope").is_err());
        assert!(keycode_for("").is_err());
    }

    #[test]
    fn mouse_names() {
        assert_eq!(mouse_button("lmb"), Some(ev(EvdevKey::BTN_LEFT)));
        assert_eq!(mouse_button("Mouse4"), Some(ev(EvdevKey::BTN_SIDE)));
        assert_eq!(mouse_button("nope"), None);
        // Side buttons are heard under both names drivers use.
        assert_eq!(mouse_trigger_codes("mouse4").len(), 2);
        assert_eq!(mouse_trigger_codes("mouse5").len(), 2);
        assert_eq!(mouse_trigger_codes("rmb"), vec![ev(EvdevKey::BTN_RIGHT)]);
    }

    #[test]
    fn qt_sequences() {
        assert_eq!(qt_sequence("F9").unwrap(), "F9");
        assert_eq!(qt_sequence("ctrl+f9").unwrap(), "Ctrl+F9");
        assert_eq!(qt_sequence("alt+shift+x").unwrap(), "Alt+Shift+X");
        assert_eq!(qt_sequence("win+escape").unwrap(), "Meta+Esc");
        assert_eq!(qt_sequence("control+ctrl+home").unwrap(), "Ctrl+Home");
        assert!(qt_sequence("lmb").is_err());
    }
}