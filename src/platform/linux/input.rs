//! Input on Linux: a uinput virtual keyboard/mouse for injecting events, and
//! evdev for watching the physical mice. The watcher only reports button
//! presses and device changes; what they mean (toggle, quick pause) is the
//! engine's decision. It reads the real devices directly, so clicks keysender
//! itself injects never count — and it only listens: the game still gets the
//! clicks.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, Device, EventType, KeyCode as EvdevKey, InputEvent as EvdevEvent, RelativeAxisCode};

use crate::platform::{InputEvent, Injector, KeyCode, MousePress, MouseWatch};

/// Name of the virtual device, so the mouse watcher can skip it.
pub const VIRTUAL_NAME: &str = "keysender virtual input";
/// Seconds between looking for (un)plugged mice.
const RESCAN: Duration = Duration::from_secs(3);

/// The uinput virtual keyboard + mouse.
struct UinputInjector {
    device: VirtualDevice,
}

impl Injector for UinputInjector {
    fn emit(&mut self, events: &[InputEvent]) -> std::io::Result<()> {
        let mapped: Vec<EvdevEvent> = events
            .iter()
            .map(|ev| match ev {
                InputEvent::Key(code, value) => EvdevEvent::new(EventType::KEY.0, code.0, *value),
                InputEvent::Wheel(dir) => EvdevEvent::new(EventType::RELATIVE.0, RelativeAxisCode::REL_WHEEL.0, *dir),
            })
            .collect();
        self.device.emit(&mapped)
    }
}

/// Opens the virtual device. The error message says what to do about it, so
/// the engine only has to log it.
pub fn open_injector() -> Result<Box<dyn Injector>, String> {
    // All ordinary keyboard keys plus the five mouse buttons.
    let mut keys = AttributeSet::<EvdevKey>::new();
    for code in EvdevKey::KEY_ESC.code()..=EvdevKey::KEY_MICMUTE.code() {
        keys.insert(EvdevKey::new(code));
    }
    for code in EvdevKey::BTN_LEFT.code()..=EvdevKey::BTN_EXTRA.code() {
        keys.insert(EvdevKey::new(code));
    }
    let mut axes = AttributeSet::<RelativeAxisCode>::new();
    for axis in [RelativeAxisCode::REL_X, RelativeAxisCode::REL_Y, RelativeAxisCode::REL_WHEEL] {
        axes.insert(axis);
    }
    let device = VirtualDevice::builder()
        .map(|b| b.name(VIRTUAL_NAME))
        .and_then(|b| b.with_keys(&keys))
        .and_then(|b| b.with_relative_axes(&axes))
        .and_then(|b| b.build())
        .map_err(|err| {
            format!(
                "cannot open /dev/uinput: {err}. Your user needs write access to it \
                 (e.g. a udev rule with TAG+=\"uaccess\"). Nothing can be sent."
            )
        })?;
    Ok(Box::new(UinputInjector { device }))
}

/// What a mouse reader thread reports to the watcher.
enum MouseEvent {
    /// A button went down on a physical mouse.
    Down(KeyCode, SystemTime),
    /// The device disappeared.
    Lost(PathBuf, String),
}

/// Watches the physical mice and forwards every button press.
struct MouseWatcher {
    log: Arc<dyn Fn(String) + Send + Sync>,
    /// Presses go to the engine from here.
    tx: Sender<MousePress>,
    /// Device reports come in here.
    rx: mpsc::Receiver<MouseEvent>,
    /// Device nodes seen at the last scan.
    known: HashSet<PathBuf>,
    watched: HashSet<PathBuf>,
    count: Arc<AtomicUsize>,
}

/// Starts watching the mice. `log` records what the watcher notices (devices
/// appearing, disappearing, or being grabbed elsewhere); every button press
/// is sent on `tx`. Returns a handle reporting how many mice are watched.
pub fn spawn_mouse_watcher(log: impl Fn(String) + Send + Sync + 'static, tx: Sender<MousePress>) -> MouseWatch {
    let (itx, irx) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let mut watcher = MouseWatcher {
        log: Arc::new(log),
        tx,
        rx: irx,
        known: HashSet::new(),
        watched: HashSet::new(),
        count: count.clone(),
    };
    watcher.scan(&itx);
    thread::Builder::new().name("mouse-watcher".into()).spawn(move || watcher.run(itx)).expect("spawn thread");
    MouseWatch::new(count)
}

impl MouseWatcher {
    fn scan(&mut self, itx: &Sender<MouseEvent>) {
        let Ok(dir) = std::fs::read_dir("/dev/input") else { return };
        let paths: HashSet<PathBuf> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event")))
            .collect();
        if paths == self.known {
            return;
        }
        for path in paths.difference(&self.known.clone()) {
            if self.watched.contains(path) {
                continue;
            }
            // Not readable by this user -> skip.
            let Ok(mut dev) = Device::open(path) else { continue };
            let name = dev.name().unwrap_or("?").to_string();
            let is_mouse = dev.supported_keys().is_some_and(|k| k.contains(EvdevKey::BTN_LEFT));
            if name == VIRTUAL_NAME || !is_mouse {
                continue;
            }
            // Another program holding the device exclusively starves us of its events.
            if dev.grab().is_ok() {
                let _ = dev.ungrab();
                (self.log)(format!("mouse watcher: watching {name:?}"));
            } else {
                (self.log)(format!(
                    "mouse watcher: {name:?} is grabbed by another program (e.g. a mouse remapper), \
                     so its clicks are only visible on that program's virtual device."
                ));
            }
            self.watched.insert(path.clone());
            let (tx, path) = (itx.clone(), path.clone());
            thread::Builder::new()
                .name("mouse-reader".into())
                .spawn(move || read_mouse(dev, path, name, tx))
                .expect("spawn thread");
        }
        self.known = paths;
        self.count.store(self.watched.len(), SeqCst);
    }

    fn run(mut self, itx: Sender<MouseEvent>) {
        let mut last_scan = Instant::now();
        loop {
            if last_scan.elapsed() >= RESCAN {
                last_scan = Instant::now();
                self.scan(&itx);
            }
            match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(MouseEvent::Down(code, at)) => {
                    if self.tx.send(MousePress { code, at }).is_err() {
                        return; // the engine is gone
                    }
                }
                Ok(MouseEvent::Lost(path, name)) => {
                    self.watched.remove(&path);
                    self.known.remove(&path); // look at this path again on the next scan
                    self.count.store(self.watched.len(), SeqCst);
                    (self.log)(format!("mouse watcher: lost {name:?}"));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

fn read_mouse(mut dev: Device, path: PathBuf, name: String, tx: Sender<MouseEvent>) {
    loop {
        let events = match dev.fetch_events() {
            Ok(events) => events,
            Err(_) => {
                let _ = tx.send(MouseEvent::Lost(path, name));
                return;
            }
        };
        for ev in events {
            if ev.event_type() == EventType::KEY
                && ev.value() == 1
                && tx.send(MouseEvent::Down(KeyCode(ev.code()), ev.timestamp())).is_err()
            {
                return;
            }
        }
    }
}