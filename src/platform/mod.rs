//! The platform abstraction: everything that touches the operating system —
//! injecting input, watching the physical mice, global hotkeys and window
//! focus — lives behind the types and functions of this module.
//!
//! The Linux implementation (a uinput virtual device, evdev mouse reading and
//! a KWin helper script over D-Bus) is in [`linux`]; the Windows one (which
//! will use SendInput, raw input and RegisterHotKey) slots in behind the same
//! names. The engine, the config and the interface never see either directly.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;
use std::time::SystemTime;

use crate::keys::Triggers;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub use linux::{
    connect_desktop, keycode_for, left_mouse_button, modifier, mouse_button, mouse_trigger_codes,
    open_injector, pick_file, spawn_mouse_watcher,
};

#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "windows")]
pub use windows::{
    connect_desktop, keycode_for, left_mouse_button, modifier, mouse_button, mouse_trigger_codes,
    open_injector, pick_file, spawn_mouse_watcher,
};

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
compile_error!("keysender supports Linux and Windows for now");

/// A key or mouse-button code, numbered the way the current platform wants
/// it: evdev codes on Linux, virtual-key codes on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyCode(pub u16);

/// One event to inject into the desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEvent {
    /// A key or mouse button: value 1 presses it, 0 releases it.
    Key(KeyCode, i32),
    /// Scroll one notch: +1 up, -1 down.
    Wheel(i32),
}

/// A button press observed on a physical mouse.
#[derive(Debug, Clone, Copy)]
pub struct MousePress {
    pub code: KeyCode,
    /// When the device reported the press.
    pub at: SystemTime,
}

/// Sends injected events to the desktop — a virtual keyboard/mouse on Linux,
/// `SendInput` on Windows.
pub trait Injector: Send {
    fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()>;
}

/// A sequence's independent toggle hotkey, as the platform registers it:
/// `pos` is the sequence's position in the active configuration (the index
/// [`Engine::toggle_own`](crate::engine::Engine::toggle_own) flips), `combo`
/// the key as written ("F5", "ctrl+F9").
#[derive(Debug, Clone)]
pub struct OwnKey {
    pub pos: usize,
    pub combo: String,
}

/// Global hotkeys and window-focus reporting: registers the hotkey triggers
/// and tells the engine when the focused window changes.
pub trait Desktop: Send + Sync {
    /// (Re-)register the global hotkey and every sequence's independent one.
    /// `Ok(Some(warning))` means at least one trigger could not be bound (it
    /// is taken by something else).
    fn set_hotkey(&self, triggers: &Triggers, own: &[OwnKey]) -> Result<Option<String>, String>;
    /// Unregister everything. Safe to call more than once.
    fn stop(&self);
}

/// Keeps track of how many physical mice are being watched; the engine warns
/// when a mouse trigger or the quick pause is configured but nothing is
/// readable.
pub struct MouseWatch {
    count: Arc<AtomicUsize>,
}

impl MouseWatch {
    pub(crate) fn new(count: Arc<AtomicUsize>) -> Self {
        Self { count }
    }
    /// How many mice are currently watched.
    pub fn count(&self) -> usize {
        self.count.load(SeqCst)
    }
}