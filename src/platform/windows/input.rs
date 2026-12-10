//! Input on Windows: `SendInput` for injecting events, raw input for watching
//! the physical mice. The watcher only listens — events keysender injects go
//! through `SendInput`, which raw input never reports — so its own clicks
//! never count as physical presses, and the game still gets every click.

use std::cell::RefCell;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::SystemTime;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, MAPVK_VK_TO_VSC, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, MapVirtualKeyW,
    SendInput, VK_DIVIDE, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_INSERT, VK_LBUTTON, VK_LEFT, VK_LWIN,
    VK_MBUTTON, VK_NEXT, VK_PRIOR, VK_RBUTTON, VK_RCONTROL, VK_RIGHT, VK_RMENU, VK_RWIN, VK_SNAPSHOT, VK_UP,
    VK_XBUTTON1, VK_XBUTTON2, VIRTUAL_KEY,
};
use windows::Win32::UI::Input::{
    HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RAWINPUTDEVICELIST, RAWINPUTHEADER,
    GetRawInputData, GetRawInputDeviceList, RegisterRawInputDevices, RID_INPUT, RIM_TYPEMOUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, GetMessageW, MSG, RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_5_DOWN,
    RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_DOWN, SetTimer,
    TranslateMessage, WM_INPUT, WM_TIMER,
};

use crate::platform::{InputEvent, Injector, KeyCode, MousePress, MouseWatch};

/// One wheel notch is 120 units, the way `MOUSEEVENTF_WHEEL` wants it.
const WHEEL_DELTA: i32 = 120;

/// The mouse buttons' virtual keys as consts, so they can be match patterns.
const LBUTTON: u16 = VK_LBUTTON.0;
const RBUTTON: u16 = VK_RBUTTON.0;
const MBUTTON: u16 = VK_MBUTTON.0;
const XBUTTON1: u16 = VK_XBUTTON1.0;
const XBUTTON2: u16 = VK_XBUTTON2.0;

/// The virtual keys whose scan codes carry the extended (E0) prefix.
const EXTENDED: &[u16] = &[
    VK_LEFT.0,
    VK_UP.0,
    VK_RIGHT.0,
    VK_DOWN.0,
    VK_END.0,
    VK_HOME.0,
    VK_PRIOR.0,
    VK_NEXT.0,
    VK_INSERT.0,
    VK_DELETE.0,
    VK_LWIN.0,
    VK_RWIN.0,
    VK_RCONTROL.0,
    VK_RMENU.0,
    VK_DIVIDE.0,
    VK_SNAPSHOT.0,
];

/// `SendInput` is the virtual keyboard and mouse: there is no device to open,
/// so nothing here can fail until an event is actually sent.
struct SendInputInjector;

impl Injector for SendInputInjector {
    fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()> {
        let inputs: Vec<INPUT> = events.iter().map(event_input).collect();
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if (sent as usize) != inputs.len() {
            // A locked desktop or an elevated target window silently drops
            // injected events; say so instead of pretending they went out.
            return Err(std::io::Error::other(
                "SendInput dropped events (is the screen locked, or is the target window running elevated?)",
            ));
        }
        Ok(())
    }
}

/// There is no device to open on Windows.
pub fn open_injector() -> Result<Box<dyn Injector>, String> {
    Ok(Box::new(SendInputInjector))
}

fn event_input(ev: &InputEvent) -> INPUT {
    match ev {
        InputEvent::Key(code, value) => key_input(code, *value),
        InputEvent::Wheel(dir) => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: (*dir * WHEEL_DELTA) as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(MOUSEEVENTF_WHEEL.0),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    }
}

fn key_input(code: &KeyCode, value: i32) -> INPUT {
    let up = value == 0;
    let mouse = |down: u32, release: u32, data: u32| INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data,
                dwFlags: MOUSE_EVENT_FLAGS(if up { release } else { down }),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    match code.0 {
        LBUTTON => mouse(MOUSEEVENTF_LEFTDOWN.0, MOUSEEVENTF_LEFTUP.0, 0),
        RBUTTON => mouse(MOUSEEVENTF_RIGHTDOWN.0, MOUSEEVENTF_RIGHTUP.0, 0),
        MBUTTON => mouse(MOUSEEVENTF_MIDDLEDOWN.0, MOUSEEVENTF_MIDDLEUP.0, 0),
        // The side buttons travel as X buttons, numbered in the data.
        XBUTTON1 => mouse(MOUSEEVENTF_XDOWN.0, MOUSEEVENTF_XUP.0, 1),
        XBUTTON2 => mouse(MOUSEEVENTF_XDOWN.0, MOUSEEVENTF_XUP.0, 2),
        vk => keyboard_input(vk, up),
    }
}

fn keyboard_input(vk: u16, up: bool) -> INPUT {
    // The scan code rides along so games reading scancodes (DirectInput and
    // friends) see the press; the virtual key goes with it for everyone
    // else. A key without a scancode falls back to virtual-key-only.
    let mut flags = if up { KEYEVENTF_KEYUP.0 } else { 0 };
    let mut scan = 0u16;
    let raw = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) };
    let make = (raw & 0xFF) as u16;
    if make != 0 {
        scan = make;
        flags |= KEYEVENTF_SCANCODE.0;
        if EXTENDED.contains(&vk) {
            flags |= KEYEVENTF_EXTENDEDKEY.0;
        }
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: KEYBD_EVENT_FLAGS(flags),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

// ---- the physical mice -----------------------------------------------------

/// Seconds between counting the mice again, so plugging or unplugging one is
/// noticed without waiting for a click.
const RESCAN_MS: u32 = 3000;

/// What the watcher's message procedure hands itself.
struct WatchState {
    /// Presses go to the engine from here.
    tx: Sender<MousePress>,
    /// How many mice the last scan saw, for the "nothing changed" shortcut.
    last_count: usize,
    count: Arc<AtomicUsize>,
    log: Arc<dyn Fn(String) + Send + Sync>,
}

thread_local! {
    static WATCH: RefCell<Option<WatchState>> = const { RefCell::new(None) };
}

/// Starts watching the mice: a hidden window on a thread of its own receives
/// raw input for every mouse on the system and forwards the button presses,
/// and a timer recounts the mice now and then. Returns a handle reporting how
/// many mice are watched.
pub fn spawn_mouse_watcher(log: impl Fn(String) + Send + Sync + 'static, tx: Sender<MousePress>) -> MouseWatch {
    let count = Arc::new(AtomicUsize::new(0));
    let state = WatchState { tx, last_count: usize::MAX, count: count.clone(), log: Arc::new(log) };
    thread::Builder::new()
        .name("mouse-watcher".into())
        .spawn(move || watch_mice(state))
        .expect("spawn thread");
    MouseWatch::new(count)
}

fn watch_mice(state: WatchState) {
    WATCH.with(|w| *w.borrow_mut() = Some(state));
    let hwnd = super::hidden_window("keysender-raw-mice", Some(watch_proc));
    // Usage page 1, usage 2: the mice. No flag: the reports arrive as
    // WM_INPUT on our window and stay with it.
    let device = [RAWINPUTDEVICE {
        usUsagePage: 0x01,
        usUsage: 0x02,
        dwFlags: RAWINPUTDEVICE_FLAGS(0),
        hwndTarget: hwnd,
    }];
    if let Err(err) = unsafe { RegisterRawInputDevices(&device, std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        WATCH.with(|w| {
            if let Some(state) = &*w.borrow() {
                (state.log)(format!("mouse watcher: raw input registration failed: {err}"));
            }
        });
        return;
    }
    // Count the mice now and then, so the engine's "nothing is readable"
    // warning is right from the start instead of after the first click.
    scan_mice();
    unsafe { SetTimer(Some(hwnd), 1, RESCAN_MS, None) };
    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        let _ = unsafe { TranslateMessage(&msg) };
        unsafe { DispatchMessageW(&msg) };
    }
}

unsafe extern "system" fn watch_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => {
            read_raw_mouse(HRAWINPUT(lp.0 as *mut core::ffi::c_void));
            LRESULT(0)
        }
        WM_TIMER => {
            scan_mice();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// How many mice the system has right now, as the raw-input device list sees
/// them; logs and stores the count whenever it changes.
fn scan_mice() {
    let mut num = 0u32;
    unsafe { GetRawInputDeviceList(None, &mut num, std::mem::size_of::<RAWINPUTDEVICELIST>() as u32) };
    if num == 0 {
        return;
    }
    let mut list = vec![RAWINPUTDEVICELIST::default(); num as usize];
    let got = unsafe {
        GetRawInputDeviceList(
            Some(list.as_mut_ptr()),
            &mut num,
            std::mem::size_of::<RAWINPUTDEVICELIST>() as u32,
        )
    };
    if (got as usize) != num as usize {
        return;
    }
    let mice = list.iter().filter(|d| d.dwType == RIM_TYPEMOUSE).count();
    WATCH.with(|w| {
        let Ok(mut guard) = w.try_borrow_mut() else { return };
        let Some(state) = guard.as_mut() else { return };
        if state.last_count == mice {
            return;
        }
        state.last_count = mice;
        state.count.store(mice, SeqCst);
        (state.log)(format!("mouse watcher: {mice} physical mouse(s)"));
    });
}

fn read_raw_mouse(hraw: HRAWINPUT) {
    // Ask for the size, then read the report into a buffer of exactly that.
    let mut size = 0u32;
    unsafe { GetRawInputData(hraw, RID_INPUT, None, &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32) };
    if size == 0 {
        return;
    }
    let mut buf = vec![0u8; size as usize];
    let got = unsafe {
        GetRawInputData(
            hraw,
            RID_INPUT,
            Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if (got as usize) != size as usize {
        return;
    }
    let input = unsafe { &*(buf.as_ptr() as *const RAWINPUT) };
    if input.header.dwType != RIM_TYPEMOUSE.0 {
        return;
    }
    let down = unsafe { input.data.mouse.Anonymous.Anonymous.usButtonFlags } as u32;
    WATCH.with(|w| {
        let Ok(guard) = w.try_borrow() else { return };
        let Some(state) = guard.as_ref() else { return };
        let press = |code: u16| {
            let _ = state.tx.send(MousePress { code: KeyCode(code), at: SystemTime::now() });
        };
        if down & RI_MOUSE_LEFT_BUTTON_DOWN != 0 {
            press(LBUTTON);
        }
        if down & RI_MOUSE_RIGHT_BUTTON_DOWN != 0 {
            press(RBUTTON);
        }
        if down & RI_MOUSE_MIDDLE_BUTTON_DOWN != 0 {
            press(MBUTTON);
        }
        if down & RI_MOUSE_BUTTON_4_DOWN != 0 {
            press(XBUTTON1);
        }
        if down & RI_MOUSE_BUTTON_5_DOWN != 0 {
            press(XBUTTON2);
        }
    });
}
