//! The part that actually sends input: one thread per sequence driving the
//! platform [`Injector`], and a policy loop over the presses the platform's
//! mouse watcher reports (mouse hotkey triggers, double-click quick pause).
//!
//! Everything operating-system specific lives in [`crate::platform`]; this
//! file only decides *what* to send and *when*.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::Local;

use crate::config::{HoldSeq, Profile, Sequence, Step};
use crate::keys::Action;
use crate::platform::{self, InputEvent, Injector, MousePress, MouseWatch};

const LOG_LINES: usize = 200;
/// How a log timestamp reads: hour, minute, second, millisecond.
const LOG_TIME: &str = "%H:%M:%S%.3f";
/// How often idle threads look at the on/off state.
const TICK: Duration = Duration::from_millis(10);

/// What kind of event a log line records. The interface paints each kind in
/// its own colour, so a session can be followed at a glance: what the user
/// clicked, what was sent, what the environment did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogCat {
    /// The user acted in the interface: tabs, buttons, language, theme.
    Ui,
    /// Something was sent, or a sending trigger changed state.
    Send,
    /// Window and focus detection.
    Window,
    /// Everything else: devices, errors, the config file.
    System,
}

impl LogCat {
    /// The short tag painted in front of a log line.
    pub fn label(self) -> &'static str {
        match self {
            LogCat::Ui => "UI",
            LogCat::Send => "SEND",
            LogCat::Window => "WIN",
            LogCat::System => "SYS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Off,
    Sending,
    /// On, but suspended by a double click.
    Paused,
    /// On, but the target window is not focused.
    WaitingForFocus,
}

pub struct Engine {
    enabled: AtomicBool,
    /// Per-sequence on/off, indexed by the sequence's position in the active
    /// configuration; only read for sequences with their own hotkey on.
    own_on: Mutex<Vec<bool>>,
    focused: AtomicBool,
    /// Title, class and app id of the window that has focus, as the platform
    /// reported it.
    active_window: Mutex<[String; 3]>,
    /// Deadline of a quick pause.
    paused_until: Mutex<Option<Instant>>,
    profile: Mutex<Arc<Profile>>,
    /// Bumped on every `apply`; runner threads of older generations exit.
    generation: AtomicU64,
    /// The platform's virtual input device, once it could be opened.
    injector: Mutex<Option<Box<dyn Injector>>>,
    /// How many physical mice the platform watcher sees.
    mouse_watch: Mutex<Option<MouseWatch>>,
    /// Log entries as `(timestamp, category, message)`, oldest first.
    log: Mutex<VecDeque<(String, LogCat, String)>>,
    /// Total number of log lines ever emitted; changes with every new line,
    /// even once the ring above is full. Lets the UI spot new entries.
    log_count: AtomicU64,
    /// Bumped whenever something the UI shows may have changed.
    version: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Engine {
    /// Opens the virtual input device and starts watching the mice. Never
    /// fails: if the device cannot be opened the problem is logged and
    /// nothing is sent.
    pub fn new() -> Arc<Self> {
        let engine = Arc::new(Engine {
            enabled: AtomicBool::new(false),
            own_on: Mutex::new(Vec::new()),
            focused: AtomicBool::new(false),
            active_window: Mutex::new(Default::default()),
            paused_until: Mutex::new(None),
            profile: Mutex::new(Arc::new(Profile::default())),
            generation: AtomicU64::new(0),
            injector: Mutex::new(None),
            mouse_watch: Mutex::new(None),
            log: Mutex::new(VecDeque::new()),
            log_count: AtomicU64::new(0),
            version: AtomicU64::new(0),
        });
        match platform::open_injector() {
            Ok(injector) => *lock(&engine.injector) = Some(injector),
            Err(err) => engine.log(format!("ERROR: {err}")),
        }
        // Mouse presses arrive on a channel; the policy loop below decides
        // what they mean, the platform watcher only reports them.
        let (tx, rx) = mpsc::channel();
        let log = {
            let engine = engine.clone();
            move |msg: String| engine.log(msg)
        };
        *lock(&engine.mouse_watch) = Some(platform::spawn_mouse_watcher(log, tx));
        let policy = engine.clone();
        thread::Builder::new().name("mouse-policy".into()).spawn(move || policy.run_mouse_policy(rx)).expect("spawn thread");
        engine
    }

    pub fn has_device(&self) -> bool {
        lock(&self.injector).is_some()
    }

    // ---- state shown by the UI -------------------------------------------

    pub fn log(&self, line: impl Into<String>) {
        self.log_cat(LogCat::System, line);
    }

    /// Log a line under a category, so the interface can colour the kind of
    /// event apart from the others.
    pub fn log_cat(&self, cat: LogCat, line: impl Into<String>) {
        let line = line.into();
        let stamp = Local::now().format(LOG_TIME).to_string();
        eprintln!("[keysender] {stamp} {line}");
        let mut log = lock(&self.log);
        if log.len() == LOG_LINES {
            log.pop_front();
        }
        log.push_back((stamp, cat, line));
        drop(log);
        self.log_count.fetch_add(1, SeqCst);
        self.touch();
    }

    /// Every log line, oldest first: `(timestamp, category, message)`.
    pub fn log_lines(&self) -> Vec<(String, LogCat, String)> {
        lock(&self.log).iter().cloned().collect()
    }

    /// How many log lines have been emitted so far. Changes with every new
    /// line, even once [`log_lines`](Self::log_lines) is back at its cap.
    pub fn log_count(&self) -> u64 {
        self.log_count.load(SeqCst)
    }

    fn touch(&self) {
        self.version.fetch_add(1, SeqCst);
    }

    /// Changes whenever [`status`](Self::status) or the log may have changed.
    pub fn version(&self) -> u64 {
        self.version.load(SeqCst)
    }

    pub fn status(&self) -> Status {
        if !self.is_enabled() {
            Status::Off
        } else if self.is_paused() {
            Status::Paused
        } else if lock(&self.profile).needs_focus() && !self.focused.load(SeqCst) {
            Status::WaitingForFocus
        } else {
            Status::Sending
        }
    }

    // ---- control ----------------------------------------------------------

    pub fn profile(&self) -> Arc<Profile> {
        lock(&self.profile).clone()
    }

    /// Switch to a new config. Sending stays on if it was on; every sequence
    /// restarts from its first step.
    pub fn apply(self: &Arc<Self>, profile: Profile) {
        let profile = Arc::new(profile);
        // Take the generation under the profile lock so two applies cannot interleave.
        let generation = {
            let mut current = lock(&self.profile);
            *current = profile.clone();
            self.generation.fetch_add(1, SeqCst) + 1
        };
        // Sequences come up as the config says: the off switch is saved, so
        // a sequence the user switched off stays off until switched on.
        let mut own = vec![true; profile.sequences.len() + profile.hold_steps.len()];
        for seq in &profile.sequences {
            own[seq.pos] = !seq.off;
        }
        for hold in &profile.hold_steps {
            own[hold.pos] = !hold.off;
        }
        *lock(&self.own_on) = own;
        for seq in profile.sequences.iter().cloned() {
            let engine = self.clone();
            thread::Builder::new()
                .name(format!("seq-{}", seq.name))
                .spawn(move || engine.run_sequence(generation, seq))
                .expect("spawn thread");
        }
        for hold in profile.hold_steps.iter().cloned() {
            let engine = self.clone();
            thread::Builder::new()
                .name(format!("hold-{}", hold.pos))
                .spawn(move || engine.run_hold(generation, hold))
                .expect("spawn thread");
        }
        let mice = lock(&self.mouse_watch).as_ref().map_or(0, MouseWatch::count);
        if (profile.quick_pause > 0.0 || !profile.toggle_codes.is_empty()) && mice == 0 {
            self.log("WARNING: quick pause or a mouse hotkey trigger is set, but no mouse device is readable by your user.");
        }
        self.update_focus(); // the target window may have changed
        self.touch();
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(SeqCst)
    }

    pub fn set_enabled(&self, on: bool) {
        if on {
            *lock(&self.paused_until) = None;
        }
        if self.enabled.swap(on, SeqCst) != on {
            self.log_cat(LogCat::Send, if on { "ON" } else { "OFF" });
        }
    }

    pub fn toggle(&self) {
        self.set_enabled(!self.is_enabled())
    }

    /// Whether one sequence is switched on: the secondary switch every
    /// sequence has, flipped by its dot in the UI or by its independent
    /// hotkey. Sending runs a sequence only while this and the global
    /// switch are on.
    pub fn seq_on(&self, pos: usize) -> bool {
        lock(&self.own_on).get(pos).copied().unwrap_or(true)
    }

    /// The on/off state of every sequence, in position order. The UI mirrors
    /// it into the form so the saved config carries the state across
    /// sessions.
    pub fn own_flags(&self) -> Vec<bool> {
        lock(&self.own_on).clone()
    }

    /// Flip one sequence's on/off switch — its dot was clicked or its
    /// independent hotkey pressed — and log what it did.
    pub fn toggle_own(&self, pos: usize) {
        let name = {
            let profile = self.profile();
            profile
                .sequences
                .iter()
                .find(|s| s.pos == pos)
                .map(|s| s.name.clone())
                .or_else(|| profile.hold_steps.iter().find(|h| h.pos == pos).map(|h| h.step.label.clone()))
                .unwrap_or_else(|| format!("seq{}", pos + 1))
        };
        let on = {
            let mut own = lock(&self.own_on);
            let Some(slot) = own.get_mut(pos) else { return };
            *slot = !*slot;
            *slot
        };
        self.log_cat(LogCat::Send, format!("sequence {name}: {}", if on { "ON" } else { "OFF" }));
    }

    /// Called with the title / class / app id of the window that just got focus.
    pub fn window_activated(&self, caption: &str, class: &str, name: &str) {
        *lock(&self.active_window) = [caption.into(), class.into(), name.into()];
        self.update_focus();
    }

    /// Work out whether the focused window is the target window.
    fn update_focus(&self) {
        let want = lock(&self.profile).window.clone();
        let active = lock(&self.active_window).clone();
        let now = !want.is_empty() && active.join(" ").to_lowercase().contains(&want);
        let was = self.focused.swap(now, SeqCst);
        if now && !was {
            self.log_cat(LogCat::Window, format!("target window focused: {:?} class={:?}", active[0], active[1]));
        } else if was && !now {
            self.log_cat(LogCat::Window, "target window lost focus");
        }
    }

    /// Stop everything and destroy the virtual device, which also releases
    /// anything still held down.
    pub fn shutdown(&self) {
        self.enabled.store(false, SeqCst);
        *lock(&self.own_on) = Vec::new();
        self.generation.fetch_add(1, SeqCst);
        *lock(&self.injector) = None;
    }

    // ---- sending ----------------------------------------------------------

    fn is_paused(&self) -> bool {
        lock(&self.paused_until).is_some_and(|t| Instant::now() < t)
    }

    fn target_is_active(&self, profile: &Profile) -> bool {
        !self.is_paused() && (!profile.needs_focus() || self.focused.load(SeqCst))
    }

    fn emit(&self, step: &Step, events: &[InputEvent]) {
        if events.is_empty() {
            return;
        }
        if let Some(injector) = lock(&self.injector).as_mut()
            && let Err(err) = injector.emit(events)
        {
            self.log_cat(LogCat::Send, format!("failed to send {:?}: {err}", step.label));
        }
    }

    fn down(&self, step: &Step) {
        // Modifiers go in their own report so the game sees them first.
        let mods: Vec<_> = step.combo.mods.iter().map(|&m| InputEvent::Key(m, 1)).collect();
        self.emit(step, &mods);
        let ev = match step.combo.action {
            Action::Key(code) => InputEvent::Key(code, 1),
            Action::Wheel(dir) => InputEvent::Wheel(dir),
        };
        self.emit(step, &[ev]);
    }

    fn up(&self, step: &Step) {
        if let Action::Key(code) = step.combo.action {
            self.emit(step, &[InputEvent::Key(code, 0)]);
        }
        let mods: Vec<_> = step.combo.mods.iter().rev().map(|&m| InputEvent::Key(m, 0)).collect();
        self.emit(step, &mods);
    }

    fn current(&self, generation: u64) -> bool {
        self.generation.load(SeqCst) == generation
    }

    /// Sleep up to `seconds`; return false early once `keep_going` fails.
    fn sleep_while(&self, seconds: f64, keep_going: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return true;
            }
            if !keep_going() {
                return false;
            }
            thread::sleep(remaining.min(TICK));
        }
    }

    /// Loops through one sequence's steps while it is on. Restarts from the
    /// first step every time it is switched on.
    fn run_sequence(&self, generation: u64, seq: Sequence) {
        let profile = self.profile();
        let on = || self.is_enabled() && self.seq_on(seq.pos);
        let mut idx = 0;
        while self.current(generation) {
            if !on() {
                idx = 0;
                thread::sleep(TICK);
                continue;
            }
            if !self.target_is_active(&profile) {
                thread::sleep(TICK);
                continue;
            }
            let step = &seq.steps[idx];
            // Before the step fires, wait a freshly drawn random delay —
            // new on every trigger — so the sequence does not run at
            // perfectly even intervals. Interruptible like the other waits.
            if step.random_delay > 0.0 && !self.sleep_while(crate::rng::uniform(step.random_delay), || on() && self.current(generation)) {
                idx = 0;
                continue;
            }
            self.down(step);
            self.sleep_while(step.hold, || self.current(generation));
            self.up(step);
            idx = (idx + 1) % seq.steps.len();
            if !self.sleep_while(step.wait, || on() && self.current(generation)) {
                idx = 0;
            }
        }
    }

    /// Keeps one hold-mode sequence's key pressed for as long as the
    /// sequence is on and the target window is focused. Releases it the
    /// moment either stops.
    fn run_hold(&self, generation: u64, hold: HoldSeq) {
        let profile = self.profile();
        let mut held = false;
        loop {
            let current = self.current(generation);
            let want = current && self.is_enabled() && self.seq_on(hold.pos) && self.target_is_active(&profile);
            if want != held {
                held = want;
                if want { self.down(&hold.step) } else { self.up(&hold.step) }
            }
            if !current {
                return;
            }
            thread::sleep(TICK);
        }
    }

    /// Turns the mouse presses the platform watcher reports into behaviour:
    /// a configured mouse trigger toggles sending (debounced, since two
    /// devices may report one press), and a left double click suspends
    /// sending for the configured quick pause.
    fn run_mouse_policy(self: Arc<Self>, rx: mpsc::Receiver<MousePress>) {
        let mut last_down: Option<SystemTime> = None;
        let mut last_toggle: Option<Instant> = None;
        let mut paused = false;
        loop {
            if paused && !self.is_paused() {
                paused = false;
                if self.is_enabled() {
                    self.log_cat(LogCat::Send, "resumed");
                } else {
                    self.touch();
                }
            }
            let (code, at) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(MousePress { code, at }) => (code, at),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let profile = self.profile();
            if profile.toggle_codes.contains(&code) {
                if last_toggle.is_none_or(|t| t.elapsed() > Duration::from_millis(200)) {
                    last_toggle = Some(Instant::now());
                    self.toggle();
                }
                continue;
            }
            if code != platform::left_mouse_button() || profile.quick_pause <= 0.0 {
                continue;
            }
            let is_double = last_down
                .and_then(|prev| at.duration_since(prev).ok())
                .is_some_and(|gap| gap.as_secs_f64() <= profile.double_click);
            if !is_double {
                last_down = Some(at);
                continue;
            }
            last_down = None;
            if self.is_enabled() {
                *lock(&self.paused_until) = Some(Instant::now() + Duration::from_secs_f64(profile.quick_pause));
                paused = true;
                self.log_cat(LogCat::Send, format!("quick pause {}s", profile.quick_pause));
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::platform::linux::VIRTUAL_NAME;
    use evdev::{EventType, KeyCode};

    /// Runs a real config through a real uinput device and reads back what
    /// came out. The device is grabbed, so nothing reaches the desktop.
    #[test]
    fn sends_sequences_and_holds() {
        let engine = Engine::new();
        if !engine.has_device() {
            eprintln!("skipped: /dev/uinput is not writable");
            return;
        }
        let node = (0..50).find_map(|_| {
            thread::sleep(Duration::from_millis(20));
            evdev::enumerate().find(|(_, d)| d.name() == Some(VIRTUAL_NAME))
        });
        let Some((_, mut node)) = node else {
            eprintln!("skipped: cannot read the virtual device back from /dev/input");
            return;
        };
        node.grab().expect("grab the virtual device");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(events) = node.fetch_events() {
                for ev in events.filter(|ev| ev.event_type() == EventType::KEY) {
                    if tx.send((KeyCode::new(ev.code()), ev.value())).is_err() {
                        return;
                    }
                }
            }
        });

        let cfg: Config = toml::from_str(
            r#"
            hold = 0.01
            [[keys]]
            mode = "hold"
            steps = [{ key = "rmb" }]
            [[keys]]
            steps = [{ key = "a", wait = 0.05 }, { key = "shift+b", wait = 0.05 }]
            "#,
        )
        .unwrap();
        engine.apply(cfg.compile().unwrap());
        assert_eq!(engine.status(), Status::Off);
        thread::sleep(Duration::from_millis(100));
        assert!(rx.try_recv().is_err(), "nothing is sent while off");

        engine.set_enabled(true);
        assert_eq!(engine.status(), Status::Sending);
        thread::sleep(Duration::from_millis(400));
        engine.set_enabled(false);
        thread::sleep(Duration::from_millis(150));
        let events: Vec<(KeyCode, i32)> = rx.try_iter().collect();
        thread::sleep(Duration::from_millis(100));
        assert!(rx.try_recv().is_err(), "nothing is sent after turning off");

        use KeyCode as K;
        // The held button goes down once at the start and up once at the end.
        let rmb: Vec<_> = events.iter().filter(|(c, _)| *c == K::BTN_RIGHT).collect();
        assert_eq!(rmb, [&(K::BTN_RIGHT, 1), &(K::BTN_RIGHT, 0)], "{events:?}");
        assert_eq!(events.last(), Some(&(K::BTN_RIGHT, 0)));
        // The sequence alternates a, shift+b, with the modifier wrapped around its key.
        let seq: Vec<_> = events.iter().filter(|(c, _)| *c != K::BTN_RIGHT).copied().collect();
        let round =
            [(K::KEY_A, 1), (K::KEY_A, 0), (K::KEY_LEFTSHIFT, 1), (K::KEY_B, 1), (K::KEY_B, 0), (K::KEY_LEFTSHIFT, 0)];
        assert!(seq.len() >= 2 * round.len(), "expected a few rounds in 400ms: {seq:?}");
        for (i, ev) in seq.iter().enumerate() {
            assert_eq!(*ev, round[i % round.len()], "event {i} of {seq:?}");
        }

        // A focus requirement holds everything back until the window matches.
        let cfg: Config = toml::from_str("window = \"Diablo\"\n[[keys]]\nkey = \"1\"\ninterval = 0.05").unwrap();
        engine.apply(cfg.compile().unwrap());
        engine.set_enabled(true);
        assert_eq!(engine.status(), Status::WaitingForFocus);
        thread::sleep(Duration::from_millis(150));
        assert!(rx.try_recv().is_err(), "nothing is sent to the wrong window");
        engine.window_activated("DIABLO IV", "steam_app_1", "");
        assert_eq!(engine.status(), Status::Sending);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(rx.try_recv(), Ok((K::KEY_1, 1)));
        engine.window_activated("Konsole", "konsole", "");
        assert_eq!(engine.status(), Status::WaitingForFocus);

        engine.shutdown();
    }
}