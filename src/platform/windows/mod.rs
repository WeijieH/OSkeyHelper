//! The Windows backend: `SendInput` for injecting input, raw input for
//! watching the physical mice, `RegisterHotKey` for the global toggle and a
//! foreground-window watch for the focus requirement.
//!
//! The config's key names resolve to virtual-key codes here; [`input`] turns
//! them back into `SendInput` events — scan codes where the key has one, so
//! games that read scancodes see the press, virtual keys for everyone else.

mod desktop;
mod dialog;
mod input;

pub use desktop::connect_desktop;
pub use dialog::pick_file;
pub use input::{open_injector, spawn_mouse_watcher};

use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_ADD, VK_APPS, VK_BACK, VK_CAPITAL, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_F1, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_LEFT, VK_MULTIPLY,
    VK_NEXT, VK_NUMLOCK, VK_NUMPAD0, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7,
    VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_PAUSE, VK_PRIOR, VK_RETURN, VK_RCONTROL,
    VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SNAPSHOT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};

use crate::platform::KeyCode;

/// A virtual-key code as this crate's platform-neutral code.
fn vk(code: u16) -> KeyCode {
    KeyCode(code)
}

/// A hidden window on the calling thread, with `proc` as its window
/// procedure: the thread's message loop delivers that thread's WM_HOTKEY and
/// WM_INPUT to it. The class name is leaked — one per window, for the process
/// lifetime — because Win32 keeps a pointer to it.
pub(crate) fn hidden_window(
    class: &str,
    proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC,
) -> windows::Win32::Foundation::HWND {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    };
    use windows::core::PCWSTR;

    let hinstance = unsafe { GetModuleHandleW(PCWSTR::null()) }.map(|h| HINSTANCE(h.0)).unwrap_or_default();
    let name: Vec<u16> = class.encode_utf16().chain(std::iter::once(0)).collect();
    let class_name: &'static [u16] = Box::leak(name.into_boxed_slice());
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: proc,
        hInstance: hinstance,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    assert_ne!(unsafe { RegisterClassExW(&wc) }, 0, "cannot register the hidden window class {class:?}");
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    };
    hwnd.expect("cannot create the hidden window")
}

/// Modifier name -> the (left) key that is pressed for it.
pub fn modifier(name: &str) -> Option<KeyCode> {
    Some(match name {
        "shift" => vk(VK_LSHIFT.0),
        "ctrl" | "control" => vk(VK_LCONTROL.0),
        "alt" => vk(VK_LMENU.0),
        "super" | "win" => vk(VK_LWIN.0),
        _ => return None,
    })
}

/// Lower-cased config names (incl. the X keysym names the Python version
/// accepted) -> virtual-key codes.
pub fn keycode_for(name: &str) -> Result<KeyCode, String> {
    vk_for(name).map(vk).ok_or_else(|| format!("unknown key name {name:?}"))
}

fn vk_for(name: &str) -> Option<u16> {
    let lower = name.to_lowercase();
    // A single letter or digit is its own virtual key.
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_alphanumeric()
    {
        return Some(c as u16);
    }
    if let Some(code) = numpad_key(&lower) {
        return Some(code);
    }
    if let Some(code) = function_key(&lower) {
        return Some(code);
    }
    Some(match lower.as_str() {
        "escape" | "esc" => VK_ESCAPE.0,
        "return" | "ret" | "enter" => VK_RETURN.0,
        "backspace" => VK_BACK.0,
        "tab" => VK_TAB.0,
        "delete" | "del" => VK_DELETE.0,
        "insert" | "ins" => VK_INSERT.0,
        "home" => VK_HOME.0,
        "end" => VK_END.0,
        "page_up" | "pgup" | "prior" => VK_PRIOR.0,
        "page_down" | "pgdn" | "next" => VK_NEXT.0,
        "up" => VK_UP.0,
        "down" => VK_DOWN.0,
        "left" => VK_LEFT.0,
        "right" => VK_RIGHT.0,
        "space" => VK_SPACE.0,
        "caps_lock" | "capslock" => VK_CAPITAL.0,
        "num_lock" | "numlock" => VK_NUMLOCK.0,
        "scroll_lock" | "scrolllock" => VK_SCROLL.0,
        "print_screen" | "printscreen" | "print" | "prtsc" => VK_SNAPSHOT.0,
        "pause" => VK_PAUSE.0,
        "apps" | "menu" => VK_APPS.0,
        "shift" | "shift_l" => VK_LSHIFT.0,
        "shift_r" => VK_RSHIFT.0,
        "control" | "ctrl" | "ctrl_l" | "control_l" => VK_LCONTROL.0,
        "ctrl_r" | "control_r" => VK_RCONTROL.0,
        "alt" | "alt_l" => VK_LMENU.0,
        "alt_r" => VK_RMENU.0,
        "super" | "super_l" | "win" => VK_LWIN.0,
        "super_r" | "win_r" => VK_RWIN.0,
        "minus" | "-" => VK_OEM_MINUS.0,
        "equal" | "=" => VK_OEM_PLUS.0,
        "bracketleft" | "[" => VK_OEM_4.0,
        "bracketright" | "]" => VK_OEM_6.0,
        "semicolon" | ";" => VK_OEM_1.0,
        "apostrophe" | "'" => VK_OEM_7.0,
        "grave" | "`" => VK_OEM_3.0,
        "backslash" | "\\" => VK_OEM_5.0,
        "comma" | "," => VK_OEM_COMMA.0,
        "period" | "." => VK_OEM_PERIOD.0,
        "slash" | "/" => VK_OEM_2.0,
        "volume_up" | "volumeup" => VK_VOLUME_UP.0,
        "volume_down" | "volumedown" => VK_VOLUME_DOWN.0,
        "volume_mute" | "volumemute" => VK_VOLUME_MUTE.0,
        _ => return None,
    })
}

/// `kp_1` .. `kp_9`, `kp_enter`, ... The numpad enter is the return key as
/// far as virtual keys go; its scan code carries the extended bit, which the
/// injector cannot tell apart from the main enter — games that care about the
/// difference see the main one.
fn numpad_key(lower: &str) -> Option<u16> {
    let rest = lower.strip_prefix("kp_")?;
    let mut chars = rest.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_digit()
    {
        return Some(VK_NUMPAD0.0 + c as u16 - u16::from(b'0'));
    }
    Some(match rest {
        "enter" => VK_RETURN.0,
        "add" => VK_ADD.0,
        "subtract" => VK_SUBTRACT.0,
        "multiply" => VK_MULTIPLY.0,
        "divide" => VK_DIVIDE.0,
        "decimal" | "dot" | "period" => VK_DECIMAL.0,
        _ => return None,
    })
}

/// `f1` .. `f24`.
fn function_key(lower: &str) -> Option<u16> {
    let n: u16 = lower.strip_prefix('f')?.parse().ok()?;
    (1..=24).contains(&n).then(|| VK_F1.0 + n - 1)
}

/// The mouse-button names as written in the config. The codes are the
/// buttons' virtual keys; raw input reports them by the same numbers.
pub fn mouse_button(name: &str) -> Option<KeyCode> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2};
    Some(match name.to_lowercase().as_str() {
        "lmb" | "mouse1" | "leftclick" | "lclick" => vk(VK_LBUTTON.0),
        "rmb" | "mouse2" | "rightclick" | "rclick" => vk(VK_RBUTTON.0),
        "mmb" | "mouse3" | "middleclick" | "mclick" => vk(VK_MBUTTON.0),
        "mouse4" | "back" => vk(VK_XBUTTON1.0),
        "mouse5" | "forward" => vk(VK_XBUTTON2.0),
        _ => return None,
    })
}

/// Raw input names the side buttons consistently, so unlike evdev there is
/// one code per button, no driver aliases to listen for.
pub fn mouse_trigger_codes(name: &str) -> Vec<KeyCode> {
    mouse_button(name).map(|c| vec![c]).unwrap_or_default()
}

pub fn left_mouse_button() -> KeyCode {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_LBUTTON;
    vk(VK_LBUTTON.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_aliases() {
        assert_eq!(keycode_for("1").unwrap(), vk(u16::from(b'1')));
        assert_eq!(keycode_for("q").unwrap(), vk(0x51));
        assert_eq!(keycode_for("Q").unwrap(), vk(0x51));
        assert_eq!(keycode_for("9").unwrap(), vk(0x39));
        assert_eq!(keycode_for("F9").unwrap(), vk(0x78));
        assert_eq!(keycode_for("f24").unwrap(), vk(0x87));
        assert_eq!(keycode_for("Escape").unwrap(), vk(VK_ESCAPE.0));
        assert_eq!(keycode_for("Return").unwrap(), vk(VK_RETURN.0));
        assert_eq!(keycode_for("/").unwrap(), vk(VK_OEM_2.0));
        assert_eq!(keycode_for("PGUP").unwrap(), vk(VK_PRIOR.0));
        assert_eq!(keycode_for("kp_1").unwrap(), vk(VK_NUMPAD0.0 + 1));
        assert_eq!(keycode_for("kp_enter").unwrap(), vk(VK_RETURN.0));
        assert!(keycode_for("nope").is_err());
        assert!(keycode_for("").is_err());
        assert!(keycode_for("F25").is_err());
        assert!(keycode_for("kp_").is_err());
    }

    #[test]
    fn mouse_names() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LBUTTON, VK_XBUTTON1};
        assert_eq!(mouse_button("lmb"), Some(vk(VK_LBUTTON.0)));
        assert_eq!(mouse_button("Mouse4"), Some(vk(VK_XBUTTON1.0)));
        assert_eq!(mouse_button("nope"), None);
        // Raw input has no driver aliases: one code per button.
        assert_eq!(mouse_trigger_codes("mouse4"), vec![vk(VK_XBUTTON1.0)]);
        assert_eq!(mouse_trigger_codes("rmb").len(), 1);
        assert_eq!(left_mouse_button(), vk(VK_LBUTTON.0));
    }

    #[test]
    fn modifiers() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN};
        assert_eq!(modifier("shift"), Some(vk(VK_LSHIFT.0)));
        assert_eq!(modifier("ctrl"), Some(vk(VK_LCONTROL.0)));
        assert_eq!(modifier("alt"), Some(vk(VK_LMENU.0)));
        assert_eq!(modifier("win"), Some(vk(VK_LWIN.0)));
        assert_eq!(modifier("hyper"), None);
    }
}
