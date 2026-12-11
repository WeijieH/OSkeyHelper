//! The desktop side of Windows: one keysender at a time (a named mutex), the
//! global toggle hotkey (`RegisterHotKey` on a hidden window with its own
//! message loop) and a foreground-window watch for the focus requirement.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DefWindowProcW, DispatchMessageW, GetClassNameW, GetForegroundWindow, GetWindowTextW, MSG,
    PM_REMOVE, PeekMessageW, TranslateMessage, WM_HOTKEY, WM_QUIT,
};
use windows::core::w;

use crate::engine::Engine;
use crate::keys::{self, Triggers};
use crate::platform::{Desktop, OwnKey};

/// Commands from the interface thread to the desktop thread.
enum Cmd {
    /// (Re-)register the hotkeys; the answer travels back on the sender.
    Hotkey(Triggers, Vec<OwnKey>, mpsc::Sender<Result<Option<String>, String>>),
    Stop,
}

/// Independent sequence hotkeys get ids from here up, so they never collide
/// with the global ones (which take 0 and onwards).
const OWN_ID_BASE: usize = 1000;

/// The named mutex, held open for the process lifetime: Windows drops the
/// name when the last handle closes, which is at exit.
struct Singleton(#[expect(dead_code, reason = "the handle must stay open")] HANDLE);
// The handle is only ever touched from this struct; the wrappers above are
// plain pointers and not marked Send.
unsafe impl Send for Singleton {}
unsafe impl Sync for Singleton {}

struct WinDesktop {
    _singleton: Singleton,
    cmd_tx: Sender<Cmd>,
    focus_stop: Arc<AtomicBool>,
}

thread_local! {
    /// The engine, for the hotkey procedure running on the desktop thread.
    static ENGINE: Mutex<Option<Arc<Engine>>> = const { Mutex::new(None) };
}

/// Connect the desktop: claim the single-instance mutex, start the hotkey
/// thread and the foreground watch, and hand back the handle.
pub fn connect_desktop(engine: Arc<Engine>) -> Result<Arc<dyn Desktop>, String> {
    // One keysender at a time, like the Linux backend's D-Bus name: a second
    // instance would fight over the same global hotkey.
    let mutex = unsafe { CreateMutexW(None, false, w!("keysender")) }
        .map_err(|err| format!("cannot check for another running keysender: {err}"))?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Err("another keysender is already running".to_string());
    }

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let focus_stop = Arc::new(AtomicBool::new(false));
    let watched = engine.clone();
    thread::Builder::new()
        .name("desktop".into())
        .spawn(move || desktop_thread(engine, cmd_rx))
        .expect("spawn thread");
    let stop = focus_stop.clone();
    thread::Builder::new()
        .name("focus-watch".into())
        .spawn(move || focus_thread(watched, stop))
        .expect("spawn thread");
    Ok(Arc::new(WinDesktop { _singleton: Singleton(mutex), cmd_tx, focus_stop }))
}

impl Desktop for WinDesktop {
    /// (Re)register the hotkeys on the desktop thread and wait for the answer.
    fn set_hotkey(&self, triggers: &Triggers, own: &[OwnKey]) -> Result<Option<String>, String> {
        let (tx, rx) = mpsc::channel();
        self.cmd_tx
            .send(Cmd::Hotkey(triggers.clone(), own.to_vec(), tx))
            .map_err(|_| "the desktop thread is gone".to_string())?;
        rx.recv().map_err(|_| "the desktop thread is gone".to_string())?
    }

    /// Drop the hotkey and the foreground watch. Safe to call more than once.
    fn stop(&self) {
        self.focus_stop.store(true, SeqCst);
        let _ = self.cmd_tx.send(Cmd::Stop);
    }
}

fn desktop_thread(engine: Arc<Engine>, cmd_rx: Receiver<Cmd>) {
    ENGINE.with(|e| *e.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine));
    let hwnd = super::hidden_window("keysender-hotkeys", Some(desktop_proc));
    let mut ids: Vec<i32> = Vec::new();
    let mut msg = MSG::default();
    loop {
        // Pump the queue so WM_HOTKEY reaches the procedure, and look at the
        // command channel between messages.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.0 > 0 {
            if msg.message == WM_QUIT {
                unsafe { DestroyWindow(hwnd) }.ok();
                return;
            }
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        }
        match cmd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Cmd::Hotkey(triggers, own, reply)) => {
                let _ = reply.send(register_hotkeys(hwnd, &mut ids, &triggers, &own));
            }
            Ok(Cmd::Stop) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    for id in ids.drain(..) {
        unsafe { UnregisterHotKey(Some(hwnd), id) }.ok();
    }
    unsafe { DestroyWindow(hwnd) }.ok();
}

unsafe extern "system" fn desktop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_HOTKEY {
        // The id picks the target: the global switch, or one sequence's
        // independent toggle.
        let id = wp.0 as usize;
        ENGINE.with(|e| {
            if let Ok(guard) = e.try_lock()
                && let Some(engine) = &*guard
            {
                if id < OWN_ID_BASE {
                    engine.toggle();
                } else {
                    engine.toggle_own(id - OWN_ID_BASE);
                }
            }
        });
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Bind one hotkey per keyboard trigger and per independent sequence key.
/// Returns a warning when a hotkey could not be bound — something else on
/// the desktop owns it.
fn register_hotkeys(hwnd: HWND, ids: &mut Vec<i32>, triggers: &Triggers, own: &[OwnKey]) -> Result<Option<String>, String> {
    // Drop the previous binding so a changed hotkey takes effect.
    for id in ids.drain(..) {
        unsafe { UnregisterHotKey(Some(hwnd), id) }.ok();
    }
    let mut unbound = Vec::new();
    for (i, combo) in triggers.keyboard.iter().enumerate() {
        bind(hwnd, ids, i as i32, combo, &mut unbound)?;
    }
    for key in own {
        bind(hwnd, ids, (OWN_ID_BASE + key.pos) as i32, &key.combo, &mut unbound)?;
    }
    Ok((!unbound.is_empty()).then(|| {
        format!(
            "WARNING: hotkey {unbound:?} was not bound; it is probably taken by another program's global \
             shortcut. Pick a different hotkey."
        )
    }))
}

/// One `RegisterHotKey`: NOREPEAT so holding the key fires once, like a KWin
/// shortcut; the id says what the press means.
fn bind(hwnd: HWND, ids: &mut Vec<i32>, id: i32, combo: &str, unbound: &mut Vec<String>) -> Result<(), String> {
    let (mods, key) = keys::split_combo(combo)?;
    let vk = super::keycode_for(&key)?;
    let mut fs = MOD_NOREPEAT.0;
    for m in &mods {
        if let Some(modifier) = super::modifier(m) {
            fs |= match modifier.0 {
                v if v == VK_LSHIFT.0 => MOD_SHIFT.0,
                v if v == VK_LCONTROL.0 => MOD_CONTROL.0,
                v if v == VK_LMENU.0 => MOD_ALT.0,
                v if v == VK_LWIN.0 => MOD_WIN.0,
                _ => 0,
            };
        }
    }
    match unsafe { RegisterHotKey(Some(hwnd), id, HOT_KEY_MODIFIERS(fs), vk.0 as u32) } {
        Ok(()) => ids.push(id),
        Err(_) => unbound.push(combo.to_string()),
    }
    Ok(())
}

/// Report which window has focus, as it changes: the engine matches the
/// caption and the class against the configured target window. Polling is
/// plenty here — the focus requirement gates sending, it does not time it.
fn focus_thread(engine: Arc<Engine>, stop: Arc<AtomicBool>) {
    let mut last: Option<(String, String)> = None;
    while !stop.load(SeqCst) {
        let hwnd = unsafe { GetForegroundWindow() };
        if !hwnd.0.is_null() {
            let mut caption_buf = [0u16; 512];
            let caption_len = unsafe { GetWindowTextW(hwnd, &mut caption_buf) }.max(0) as usize;
            let caption = String::from_utf16_lossy(&caption_buf[..caption_len]);
            let mut class_buf = [0u16; 256];
            let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) }.max(0) as usize;
            let class = String::from_utf16_lossy(&class_buf[..class_len]);
            if last.as_ref() != Some(&(caption.clone(), class.clone())) {
                last = Some((caption.clone(), class.clone()));
                engine.window_activated(&caption, &class, "");
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
}
