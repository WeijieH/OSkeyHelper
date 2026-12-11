//! Key / mouse-button names as written in the config, parsed into the
//! platform's key codes. The name tables themselves live in the platform
//! module (evdev on Linux, virtual keys on Windows); this file only does the
//! syntax: splitting combos, telling mouse buttons from keys, and the
//! hotkey/hold-key rules.

use crate::platform::{self, KeyCode};

/// "Mouse_4" / "mouse-4" -> "mouse4"
fn mouse_name(key: &str) -> String {
    key.to_lowercase().replace(['_', '-'], "")
}

/// What a step does once its modifiers are down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Press and release a keyboard key or mouse button.
    Key(KeyCode),
    /// Scroll one notch: +1 up, -1 down.
    Wheel(i32),
}

/// A parsed key spec such as `shift+3` or `ctrl+lmb`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    pub mods: Vec<KeyCode>,
    pub action: Action,
    pub mouse: bool,
}

fn mouse_wheel(name: &str) -> Option<i32> {
    match name {
        "wheelup" | "scrollup" => Some(1),
        "wheeldown" | "scrolldown" => Some(-1),
        _ => None,
    }
}

/// `ctrl+shift+1` -> (["ctrl", "shift"], "1")
pub(crate) fn split_combo(combo: &str) -> Result<(Vec<String>, String), String> {
    let mut parts: Vec<&str> = combo.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    // "+" on its own cannot be a key name; a trailing one is a typo.
    let Some(key) = parts.pop() else {
        return Err(format!("empty key spec: {combo:?}"));
    };
    let mods: Vec<String> = parts.iter().map(|m| m.to_lowercase()).collect();
    for m in &mods {
        if platform::modifier(m).is_none() {
            return Err(format!("unknown modifier {m:?} in {combo:?}"));
        }
    }
    Ok((mods, key.to_string()))
}

pub fn parse_combo(combo: &str) -> Result<Combo, String> {
    let (mods, key) = split_combo(combo)?;
    let mname = mouse_name(&key);
    let (action, mouse) = if let Some(dir) = mouse_wheel(&mname) {
        (Action::Wheel(dir), true)
    } else if let Some(btn) = platform::mouse_button(&mname) {
        (Action::Key(btn), true)
    } else {
        (Action::Key(platform::keycode_for(&key)?), false)
    };
    Ok(Combo { mods: mods.iter().filter_map(|m| platform::modifier(m)).collect(), action, mouse })
}

/// A hotkey spec with several triggers in parallel, `F3|F9|mouse4`: each part
/// is either a mouse button — watched on the physical mice — or a keyboard
/// combination, registered as a global shortcut by the platform.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Triggers {
    /// Keyboard combos as written ("ctrl+F9"), validated; the platform
    /// registers them as global shortcuts.
    pub keyboard: Vec<String>,
    /// Codes the mouse watcher toggles on, driver aliases included.
    pub mouse: Vec<KeyCode>,
    /// The mouse triggers as written, for the status hint.
    pub mouse_names: Vec<String>,
}

pub fn parse_triggers(spec: &str) -> Result<Triggers, String> {
    let mut out = Triggers::default();
    let mut any = false;
    for part in spec.split('|') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("empty hotkey trigger in {spec:?}"));
        }
        any = true;
        let mname = mouse_name(part);
        // A bare mouse button name is a mouse trigger; anything else — a key,
        // or a combination — goes to the platform as a keyboard shortcut.
        if !mname.contains('+') && platform::mouse_button(&mname).is_some() {
            out.mouse_names.push(part.to_string());
            out.mouse.extend(platform::mouse_trigger_codes(&mname));
            continue;
        }
        // Validate as a keyboard combo: unknown modifiers or keys are errors,
        // and a mouse button is not a keyboard trigger ("ctrl+lmb" is refused).
        let (_, key) = split_combo(part)?;
        platform::keycode_for(&key)?;
        out.keyboard.push(part.to_string());
    }
    if !any {
        return Err(format!("empty hotkey spec: {spec:?}"));
    }
    Ok(out)
}

/// The combo a sequence's independent hotkey binds to: a single keyboard
/// combination like `F5` or `ctrl+F9`. Mouse buttons and wheels belong to the
/// global hotkey's mouse watcher, not to a sequence's own key.
pub fn parse_own_key(spec: &str) -> Result<Combo, String> {
    let (_, key) = split_combo(spec)?;
    let mname = mouse_name(&key);
    if !mname.contains('+') && (platform::mouse_button(&mname).is_some() || mouse_wheel(&mname).is_some()) {
        return Err(format!("{spec:?} is a mouse trigger; an independent hotkey must be a keyboard combination"));
    }
    parse_combo(spec)
}

/// The combo a hold-mode sequence binds to: a bare mouse button, or the plain
/// number and letter keys. Modifiers, function keys and symbols make no sense
/// here — a held-down Ctrl is a keyboard that stopped working.
pub fn hold_combo(name: &str) -> Result<Combo, String> {
    let bad = || format!("hold key {name:?} must be a mouse button, 1-9 or a-z");
    let name = name.trim();
    let mname = mouse_name(name);
    if !mname.contains('+') && let Some(btn) = platform::mouse_button(&mname) {
        return Ok(Combo { mods: Vec::new(), action: Action::Key(btn), mouse: true });
    }
    let mut chars = name.chars();
    let (Some(first), None) = (chars.next(), chars.next()) else { return Err(bad()) };
    let plain = first.is_ascii_alphabetic() || (first.is_ascii_digit() && first != '0');
    if !plain {
        return Err(bad());
    }
    Ok(Combo { mods: Vec::new(), action: Action::Key(platform::keycode_for(&first.to_string())?), mouse: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        let c = parse_combo("shift+3").unwrap();
        assert_eq!(c.mods.len(), 1);
        assert_eq!(c.action, Action::Key(platform::keycode_for("3").unwrap()));
        assert!(!c.mouse);

        let c = parse_combo("Ctrl + LMB").unwrap();
        assert_eq!(c.mods.len(), 1);
        assert!(c.mouse);
        assert!(matches!(c.action, Action::Key(_)));

        assert_eq!(parse_combo("wheel_down").unwrap().action, Action::Wheel(-1));
        assert!(parse_combo("mouse5").unwrap().mouse);
        assert!(parse_combo("hyper+1").is_err());
        assert!(parse_combo("").is_err());
        assert!(parse_combo("+").is_err());
    }

    #[test]
    fn triggers() {
        let t = parse_triggers("F3|F9|Mouse4").unwrap();
        assert_eq!(t.keyboard, vec!["F3".to_string(), "F9".to_string()]);
        assert_eq!(t.mouse, platform::mouse_trigger_codes("mouse4"));
        assert_eq!(t.mouse_names, vec!["Mouse4".to_string()]);
        // A mouse button alone is a valid spec; a keyboard one too.
        assert!(parse_triggers("mouse5").unwrap().keyboard.is_empty());
        assert!(parse_triggers("ctrl+F9").unwrap().mouse.is_empty());
        assert!(parse_triggers("").is_err());
        assert!(parse_triggers("F9|").is_err());
        assert!(parse_triggers("bogus").is_err());
        assert!(parse_triggers("ctrl+lmb").is_err());
    }

    #[test]
    fn hold_keys() {
        for good in ["1", "9", "a", "z", "mouse4", "RMB", "lmb"] {
            assert!(hold_combo(good).is_ok(), "{good} should be holdable");
        }
        assert!(hold_combo("mouse4").unwrap().mouse);
        assert!(!hold_combo("1").unwrap().mouse);
        for bad in ["F5", "ctrl", "shift+1", "space", "0", "nope", ""] {
            assert!(hold_combo(bad).is_err(), "{bad} should not be holdable");
        }
    }
}