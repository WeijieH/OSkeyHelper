//! The window: state at the top, the config as a form, and at the bottom a
//! collapsible log module with an optional follow (tail) mode.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui_kit::base::{SelectableText, TextSelection, TextSelectionLayer};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::switch::Switch;

use gpui_kit::component::{ActiveTheme, Disableable, IconName, Sizable, StyledExt, Theme, ThemeMode};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FontWeight, Hsla, MouseButton, ScrollHandle, SharedString, Subscription, Task,
    Window, div, px, svg,
};

use crate::config::{Config, ConfigProfile, SeqConfig, SeqMode, StepConfig, CONFIG_VERSION, MAX_SEQUENCES, MAX_STEPS};
use crate::platform::{Desktop, OwnKey};
use crate::engine::{Engine, LogCat, Status};
use crate::keys;
use crate::lang::Lang;

struct StepForm {
    id: usize,
    key: Entity<InputState>,
    delay: Entity<InputState>,
    wait: Entity<InputState>,
    hold: Entity<InputState>,
}

struct SeqForm {
    id: usize,
    name: Entity<InputState>,
    steps: Vec<StepForm>,
    /// What the sequence does while sending is on; picked in the sequence's
    /// header dropdown.
    mode: SeqMode,
    /// The sequence's on/off switch, as the saved config carries it. The dot
    /// in the header flips it (and so does the sequence's independent
    /// hotkey); the engine holds the live state and the form mirrors it so
    /// the file stays in step.
    off: bool,
    own: Entity<InputState>,
}

/// One configuration: its name (shown on its tab, edited in the
/// configuration section's rename field) and its sequences.
struct ConfigForm {
    id: usize,
    name: Entity<InputState>,
    seqs: Vec<SeqForm>,
}

/// The logo glyph: a keycap with a lightning bolt knocked out of it — "a key
/// that does the pressing for you". One path, evenodd, so the bolt is a hole:
/// gpui paints SVGs as a tinted alpha mask, which makes the hole show whatever
/// is behind the glyph and the silhouette readable at 16 px on any background.
const GLYPH_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="3 3 18 18"><path fill="#000" fill-rule="evenodd" d="M7.5 3h9A4.5 4.5 0 0 1 21 7.5v9a4.5 4.5 0 0 1-4.5 4.5h-9A4.5 4.5 0 0 1 3 16.5v-9A4.5 4.5 0 0 1 7.5 3ZM13.4 4.6 7.2 13.6h3.7L9.6 19.8l7.2-9.4h-3.9Z"/></svg>"##;

pub struct KeysenderView {
    engine: Arc<Engine>,
    desktop: Arc<dyn Desktop>,
    path: PathBuf,
    /// The interface strings.
    lang: Lang,
    /// The language code picked in the form (saved on Apply); `lang` follows it.
    language: String,
    /// The config the engine is running (and, normally, what is on disk).
    applied: Config,

    hotkey: Entity<InputState>,
    window: Entity<InputState>,
    hold: Entity<InputState>,
    quick_pause: Entity<InputState>,
    double_click: Entity<InputState>,
    require_focus: bool,
    /// The configurations, in tab order; one of them is `active` and the
    /// only one whose sequences are sent.
    configs: Vec<ConfigForm>,
    /// Index of the selected configuration tab.
    active: usize,
    next_id: usize,

    error: Option<String>,
    /// The version marker of the file on disk (empty = none): a marker that
    /// is not the program's own becomes a warning in the footer.
    file_version: String,
    /// True while the file-picker subprocess is out, so a second click does
    /// not open a second dialog on top of the first.
    dialog_open: bool,
    /// The pointer is over the start / stop glyph: hover tints the keycap
    /// itself, there is no wash behind it to light up.
    toggle_hover: bool,
    /// A file the picker returned, waiting for the next frame — where the
    /// window is at hand — to be loaded.
    pending_pick: Option<PathBuf>,
    /// Engine state at the last render, to know when to render again.
    seen: (u64, Status),
    /// The engine's per-sequence on/off state as last mirrored into the
    /// form; see [`mirror_own`](Self::mirror_own).
    own_seen: Vec<bool>,

    /// The log module at the bottom: collapsed unless the user opened it.
    log_open: bool,
    /// When on, the log view follows new entries (tails like `tail -f`).
    log_follow: bool,
    /// Scroll state of the log view, to keep it pinned to its bottom.
    log_scroll: ScrollHandle,
    /// [`Engine::log_count`](crate::engine::Engine::log_count) at the last
    /// render, to notice entries that arrived since.
    log_seen: u64,
    /// Scroll the log view to its bottom on the next render.
    log_jump: bool,
    /// The window's current size, kept current on every render; saved into
    /// the config when the window closes.
    window_size: Rc<Cell<(f64, f64)>>,
    /// The last config the form produced, shared with the process-wide
    /// cleanup: the close handler writes it out (with the live window size)
    /// even when nothing was ever changed, and exits that never reach the
    /// close fall back to it.
    last_config: Arc<Mutex<Option<Config>>>,

    _subscriptions: Vec<Subscription>,
    _poll: Task<()>,
    /// The debounced "the form changed" task; each new change replaces it.
    sync_task: Option<Task<()>>,
    /// Bumped on every change, so a task that finally runs after a newer
    /// one was scheduled knows to stand down.
    sync_gen: u64,
}

/// A duration the way the time fields show it: whole milliseconds. The
/// config and the engine keep seconds; only the form speaks milliseconds.
fn fmt_ms(seconds: f64) -> String {
    format!("{}", (seconds * 1000.0).round() as i64)
}

impl KeysenderView {
    pub fn new(
        engine: Arc<Engine>,
        desktop: Arc<dyn Desktop>,
        path: PathBuf,
        config: Config,
        lang: Lang,
        load_error: Option<String>,
        file_version: String,
        snapshot: Arc<Mutex<Option<Config>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let mut field = |placeholder: &str, cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            subscriptions.push(cx.subscribe(&state, Self::on_input));
            state
        };
        let hotkey = field("F9", cx);
        let window_name = field(&lang.ph_window, cx);
        let hold = field("30", cx);
        let quick_pause = field("0", cx);
        let double_click = field("300", cx);

        // The engine changes state from its own threads; look for that a few times a second.
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                let alive = this.update(cx, |this, cx| {
                    let now = (this.engine.version(), this.engine.status());
                    if now != this.seen {
                        this.seen = now;
                        // A sequence switched off by its dot or hotkey has
                        // to reach the form, and from there the file.
                        this.mirror_own(cx);
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });

        // Entries logged before the window existed are already "seen": the
        // log starts collapsed and jumps to the bottom when it is opened.
        let log_seen = engine.log_count();
        let language = config.language.clone();
        // Remember where the window was: render() keeps `window_size`
        // current, and when the window goes away the config file — if it
        // exists and still parses — picks the size up. A missing or broken
        // file is left alone; Apply creates or overwrites it anyway.
        let window_size = Rc::new(Cell::new((config.window_width, config.window_height)));
        // The snapshot starts as whatever loaded (or the empty config), so
        // even a run that changes nothing writes a file on the way out.
        *snapshot.lock().unwrap_or_else(|e| e.into_inner()) = Some(config.clone());
        {
            let (cell, config_cell, path) = (window_size.clone(), snapshot.clone(), path.clone());
            subscriptions.push(cx.on_window_closed(move |_, _| {
                let (width, height) = cell.get();
                // The form's last word, or — when it never got one — the
                // file as it stands; either way the size rides along.
                let mut cfg = config_cell
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
                    .or_else(|| Config::load(&path).ok().map(|(cfg, _)| cfg));
                if let Some(cfg) = &mut cfg {
                    cfg.window_width = width;
                    cfg.window_height = height;
                    if let Err(err) = cfg.save(&path) {
                        eprintln!("keysender: could not save the config: {err}");
                    }
                }
            }));
        }
        // Ctrl+C copies whatever text selection is active. The library's
        // Root element normally resolves this through its key bindings;
        // this observer is the safety net for the case where no binding
        // consumed the keystroke, and the `action.is_none()` guard keeps
        // it from ever overriding a copy that already happened.
        subscriptions.push(cx.observe_keystrokes(|_, event, window, cx| {
            let press = &event.keystroke;
            let plain_ctrl = press.modifiers.control
                && !press.modifiers.shift
                && !press.modifiers.alt
                && !press.modifiers.platform;
            if plain_ctrl && press.key.eq_ignore_ascii_case("c") && event.action.is_none() && TextSelection::has_selection(window, cx) {
                let text = TextSelection::selected_text(window, cx);
                if !text.trim().is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        }));
        let mut this = Self {
            engine,
            desktop,
            path,
            lang,
            language,
            applied: config.clone(),
            hotkey,
            window: window_name,
            hold,
            quick_pause,
            double_click,
            require_focus: true,
            configs: Vec::new(),
            active: 0,
            next_id: 0,
            error: None,
            file_version,
            dialog_open: false,
            toggle_hover: false,
            pending_pick: None,
            seen: (0, Status::Off),
            own_seen: Vec::new(),
            log_open: false,
            log_follow: true,
            log_scroll: ScrollHandle::new(),
            log_seen,
            log_jump: false,
            window_size,
            last_config: snapshot,
            _subscriptions: subscriptions,
            _poll: poll,
            sync_task: None,
            sync_gen: 0,
        };
        this.fill_form(&config, window, cx);
        this.start(&config);
        // The engine now holds the saved on/off state; remember it so the
        // first poll does not mistake it for a change.
        this.own_seen = this.engine.own_flags();
        if let Some(err) = load_error {
            this.error = Some(this.lang.err_config_defaults(&err));
        }
        this
    }

    fn on_input(&mut self, _: Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
        if matches!(event, InputEvent::Change) {
            cx.notify();
            self.schedule_sync(cx); // the form is the config: apply and save it
        }
    }

    /// The form is the config: once the typing pauses for a moment the form
    /// is validated, handed to the engine and written to the file. Every new
    /// change replaces the pending task, so typing costs nothing.
    fn schedule_sync(&mut self, cx: &mut Context<Self>) {
        self.sync_gen += 1;
        let generation = self.sync_gen;
        self.sync_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            this.update(cx, |this, cx| {
                if this.sync_gen == generation {
                    this.sync(cx);
                }
            })
            .ok();
        }));
    }

    /// Apply whatever parses and save it. A form that does not parse keeps
    /// the last good config running and shows why in the footer. Saving is
    /// retried on every sync, so a failed write does not stay failed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        match self.read_form(cx) {
            Ok(cfg) => {
                // The form parses and, below, is saved again: whatever the
                // footer showed last time (a failed save, a stale warning)
                // is stale now and gives way to this round's verdict.
                self.error = None;
                let changed = !cfg.same_modulo_off(&self.applied);
                if changed && !self.start(&cfg) {
                    cx.notify();
                    return;
                }
                if changed {
                    self.applied = cfg.clone();
                }
                *self.last_config.lock().unwrap_or_else(|e| e.into_inner()) = Some(cfg.clone());
                if let Err(err) = cfg.save(&self.path) {
                    self.engine.log(format!("could not save {}: {err}", self.path.display()));
                    self.error = Some(self.lang.err_save_failed(&err));
                } else {
                    // The file now carries this program's marker; a version
                    // warning from before the save is over.
                    self.file_version = CONFIG_VERSION.to_string();
                }
            }
            Err(err) => self.error = Some(err),
        }
        cx.notify();
    }

    /// Open the desktop's file picker and remember whatever comes back. The
    /// dialog is a subprocess on its own thread; a small task waits for it
    /// without tying up a worker, and the result is loaded on the next frame,
    /// where the window is at hand. A second click while the dialog is out
    /// does nothing.
    fn pick_config(&mut self, cx: &mut Context<Self>) {
        if self.dialog_open {
            return;
        }
        self.dialog_open = true;
        cx.notify();
        let title = self.lang.pick_config.clone();
        let dir = self.path.parent().map(|p| p.to_path_buf());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::platform::pick_file(&title, dir.as_deref()));
        });
        cx.spawn(async move |this, cx| {
            loop {
                match rx.try_recv() {
                    Ok(picked) => {
                        let _ = this.update(cx, |this, cx| {
                            this.dialog_open = false;
                            // A cancelled dialog simply closes; a file that
                            // was picked is loaded on the next frame.
                            if let Some(path) = picked {
                                this.pending_pick = Some(path);
                            }
                            cx.notify();
                        });
                        break;
                    }
                    // The thread died without answering (it cannot); give up
                    // rather than wait forever.
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let _ = this.update(cx, |this, cx| {
                            this.dialog_open = false;
                            cx.notify();
                        });
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                    }
                }
            }
        })
        .detach();
    }

    /// Load a file the user just picked: the form becomes its contents and
    /// the engine starts running them, exactly like any other change — but
    /// the file itself is left untouched until the form is edited again. A
    /// file that cannot be read is reported and replaced by an empty
    /// config; it is never fatal.
    fn load_picked(&mut self, picked: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.log_ui(format!("config file: {}", picked.display()));
        let (mut cfg, version, load_err) = match Config::load(&picked) {
            Ok((cfg, version)) => (cfg, version, None),
            // No marker to report from a file that did not parse; the error
            // below says what happened instead.
            Err(err) => (Config::default(), CONFIG_VERSION.to_string(), Some(err)),
        };
        // The live window size rides along, as it does for the loaded file.
        let (w, h) = self.window_size.get();
        cfg.window_width = w;
        cfg.window_height = h;
        self.path = picked;
        self.file_version = version;
        self.fill_form(&cfg, window, cx);
        self.applied = cfg.clone();
        *self.last_config.lock().unwrap_or_else(|e| e.into_inner()) = Some(cfg.clone());
        self.start(&cfg);
        if let Some(err) = load_err {
            self.engine.log(format!("could not load the config file: {err}"));
            self.error = Some(self.lang.err_config_load(&err));
        }
        cx.notify();
    }

    // ---- form <-> config ----------------------------------------------------

    fn new_input(&mut self, value: &str, placeholder: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value.to_string()));
        // Dropped with the view; rows come and go rarely enough not to bother pruning.
        self._subscriptions.push(cx.subscribe(&state, Self::on_input));
        state
    }

    fn new_step(&mut self, step: &StepConfig, window: &mut Window, cx: &mut Context<Self>) -> StepForm {
        self.next_id += 1;
        StepForm {
            id: self.next_id,
            key: self.new_input(&step.key, self.lang.ph_step_key.clone(), window, cx),
            wait: self.new_input(&fmt_ms(step.wait), "0".into(), window, cx),
            hold: self.new_input(&step.hold.map(fmt_ms).unwrap_or_default(), self.lang.ph_hold.clone(), window, cx),
            delay: self.new_input(&fmt_ms(step.random_delay), self.lang.ph_delay.clone(), window, cx),
        }
    }

    fn new_seq(&mut self, seq: &SeqConfig, index: usize, window: &mut Window, cx: &mut Context<Self>) -> SeqForm {
        self.next_id += 1;
        SeqForm {
            id: self.next_id,
            // The name field doubles as the sequence's heading: it shows the
            // name the user gave, and falls back to the position ("Sequence
            // 3") as a placeholder while it is still empty.
            name: self.new_input(seq.name.as_deref().unwrap_or(""), self.lang.sequence(index + 1), window, cx),
            steps: seq.steps.iter().map(|st| self.new_step(st, window, cx)).collect(),
            mode: seq.mode,
            off: seq.off,
            own: self.new_input(&seq.independent_key, self.lang.ph_own_key.clone(), window, cx),
        }
    }

    /// Switch a sequence between looping through its steps and holding one
    /// key down; re-applies and re-saves like any other change.
    fn set_seq_mode(&mut self, seq_id: usize, mode: SeqMode, cx: &mut Context<Self>) {
        let Some((ci, pos)) = self
            .configs
            .iter()
            .enumerate()
            .find_map(|(ci, cf)| cf.seqs.iter().position(|s| s.id == seq_id).map(move |pos| (ci, pos)))
        else {
            return;
        };
        let seq = &mut self.configs[ci].seqs[pos];
        if seq.mode == mode {
            return;
        }
        let name = seq.name.read(cx).value().trim().to_string();
        seq.mode = mode;
        let label = if name.is_empty() { format!("seq{}", pos + 1) } else { name };
        self.log_ui(format!("sequence {label} mode: {}", if mode == SeqMode::Hold { "hold" } else { "loop" }));
        self.schedule_sync(cx);
        cx.notify();
    }

    /// Copy the engine's per-sequence on/off state into the form so the
    /// saved config carries it: a sequence switched off by its dot or by its
    /// independent hotkey stays off in the file, and comes back off the next
    /// time the program starts. Only the active configuration's sequences
    /// have engine state; the others keep what the file said.
    fn mirror_own(&mut self, cx: &mut Context<Self>) {
        let flags = self.engine.own_flags();
        if flags == self.own_seen {
            return;
        }
        self.own_seen = flags.clone();
        let Some(cf) = self.configs.get_mut(self.active) else {
            return;
        };
        for (pos, seq) in cf.seqs.iter_mut().enumerate() {
            if let Some(&on) = flags.get(pos) {
                seq.off = !on;
            }
        }
        self.schedule_sync(cx);
    }

    /// A configuration form from its config; `index` only picks the
    /// placeholder for an empty name ("Config 3", …).
    fn new_config_form(&mut self, cfg: &ConfigProfile, index: usize, window: &mut Window, cx: &mut Context<Self>) -> ConfigForm {
        self.next_id += 1;
        ConfigForm {
            id: self.next_id,
            name: self.new_input(cfg.name.trim(), self.lang.config_name(index + 1), window, cx),
            seqs: cfg.sequences.iter().enumerate().map(|(i, seq)| self.new_seq(seq, i, window, cx)).collect(),
        }
    }

    fn fill_form(&mut self, cfg: &Config, window: &mut Window, cx: &mut Context<Self>) {
        let mut set = |state: &Entity<InputState>, value: String| {
            state.update(cx, |state, cx| state.set_value(value, window, cx));
        };
        set(&self.hotkey, cfg.hotkey.clone());
        set(&self.window, cfg.window.clone());
        set(&self.hold, fmt_ms(cfg.hold));
        set(&self.quick_pause, fmt_ms(cfg.quick_pause));
        set(&self.double_click, fmt_ms(cfg.double_click));
        self.require_focus = cfg.require_focus;
        self.configs = cfg.configs.iter().enumerate().map(|(i, c)| self.new_config_form(c, i, window, cx)).collect();
        self.active = cfg.active.min(self.configs.len().saturating_sub(1));
        cx.notify();
    }

    /// The config as currently typed into the form.
    ///
    /// Keys and durations are checked as they are typed: anything the engine
    /// could not send is reported here, in the window's language, before an
    /// Apply ever reaches the compiler's backstop. Times are entered in
    /// milliseconds and stored as the seconds the config uses.
    fn read_form(&self, cx: &App) -> Result<Config, String> {
        let text = |state: &Entity<InputState>| state.read(cx).value().trim().to_string();
        let hotkey = text(&self.hotkey);
        let Ok(triggers) = keys::parse_triggers(&hotkey) else {
            return Err(self.lang.err_bad_key(&self.lang.hotkey));
        };
        // The global hotkey's keyboard combos: an independent hotkey may not
        // repeat any of them.
        let global_combos: Vec<keys::Combo> = triggers.keyboard.iter().filter_map(|c| keys::parse_combo(c).ok()).collect();
        let hold = self.millis(&self.lang.default_hold, &text(&self.hold))?;
        let quick_pause = self.millis(&self.lang.quick_pause, &text(&self.quick_pause))?;
        let double_click = self.millis(&self.lang.double_click, &text(&self.double_click))?;
        let mut configs = Vec::new();
        for cf in &self.configs {
            let mut sequences = Vec::new();
            for (i, seq) in cf.seqs.iter().enumerate() {
                let name = Some(text(&seq.name)).filter(|n| !n.is_empty());
                let label = name.clone().unwrap_or_else(|| format!("seq{}", i + 1));
                let mut steps = Vec::new();
                if seq.mode == SeqMode::Hold {
                    // A hold sequence is a single key, kept pressed while
                    // sending is on; the timing fields do not exist here.
                    if let Some(st) = seq.steps.first() {
                        let key = text(&st.key);
                        if keys::hold_combo(&key).is_err() {
                            return Err(self.lang.err_bad_key(&self.lang.err_seq_key(&label, &key)));
                        }
                        steps.push(StepConfig { key, wait: 0.0, hold: None, random_delay: 0.0 });
                    }
                } else {
                    for st in &seq.steps {
                        let key = text(&st.key);
                        if keys::parse_combo(&key).is_err() {
                            return Err(self.lang.err_bad_key(&self.lang.err_seq_key(&label, &key)));
                        }
                        let hold = text(&st.hold);
                        let delay = text(&st.delay);
                        steps.push(StepConfig {
                            wait: self.millis(&self.lang.err_seq_wait(&label, &key), &text(&st.wait))?,
                            hold: if hold.is_empty() {
                                None
                            } else {
                                Some(self.millis(&self.lang.err_seq_hold(&label, &key), &hold)?)
                            },
                            // Empty means off; anything else must be a number.
                            random_delay: if delay.is_empty() {
                                0.0
                            } else {
                                self.millis(&self.lang.err_seq_delay(&label, &key), &delay)?
                            },
                            key,
                        });
                    }
                }
                // The independent hotkey, checked here in the window's
                // language: empty means no secondary switch; a key parses
                // and must not repeat the global hotkey.
                let independent_key = text(&seq.own);
                if !independent_key.is_empty() {
                    match keys::parse_own_key(&independent_key) {
                        Ok(combo) if global_combos.contains(&combo) => {
                            return Err(self.lang.err_own_conflict(&independent_key))
                        }
                        Ok(_) => {}
                        Err(_) => return Err(self.lang.err_bad_key(&self.lang.err_seq_key(&label, &independent_key))),
                    }
                }
                sequences.push(SeqConfig { name, steps, mode: seq.mode, independent_key, off: seq.off });
            }
            configs.push(ConfigProfile { name: text(&cf.name), sequences });
        }
        Ok(Config {
            hotkey,
            window: text(&self.window),
            require_focus: self.require_focus,
            hold,
            quick_pause,
            double_click,
            // The language picked in the dropdown; saved when applied.
            language: self.language.clone(),
            // Only set by hand in the file; carried along unchanged.
            theme_color: self.applied.theme_color.clone(),
            // The window size is not part of the form: it rides along from
            // the applied config, and the close handler saves the live one.
            window_width: self.applied.window_width,
            window_height: self.applied.window_height,
            configs,
            active: self.active,
        })
    }

    /// Parse a form field that must hold a non-negative number of
    /// milliseconds, as the seconds the config and the engine use.
    fn millis(&self, what: &str, text: &str) -> Result<f64, String> {
        let ms: f64 = text.trim().parse().map_err(|_| self.lang.err_not_number(what, text))?;
        if !ms.is_finite() {
            return Err(self.lang.err_not_number(what, text));
        }
        if ms < 0.0 {
            return Err(self.lang.err_negative(what, text));
        }
        Ok(ms / 1000.0)
    }

    /// Whether a numeric field is acceptable as typed: a finite, non-negative
    /// number. Mirrors [`millis`](Self::millis)'s error cases, so a field can
    /// frame itself in red exactly when the form would refuse to apply.
    fn num_ok(text: &str) -> bool {
        text.trim().parse::<f64>().is_ok_and(|v| v.is_finite() && v >= 0.0)
    }

    // ---- actions --------------------------------------------------------------

    /// Hand `cfg` to the engine and (re)bind the hotkey. Returns false if the config is invalid.
    fn start(&mut self, cfg: &Config) -> bool {
        let profile = match cfg.compile() {
            Ok(p) => p,
            Err(err) => {
                self.error = Some(err);
                return false;
            }
        };
        self.error = None;
        self.engine.apply(profile);
        // The keyboard triggers of the unified hotkey become KWin shortcuts;
        // the mouse ones are picked up by the engine's mouse watcher.
        let Ok(triggers) = keys::parse_triggers(&cfg.hotkey) else {
            self.error = Some(self.lang.err_bad_key(&self.lang.hotkey));
            return false;
        };
        // Every independent sequence of the configuration being switched to
        // gets its own global shortcut registered; the others' are dropped
        // by the same call.
        let own: Vec<OwnKey> = cfg
            .configs
            .get(cfg.active)
            .map_or(Vec::new(), |profile| {
                profile
                    .sequences
                    .iter()
                    .enumerate()
                    .filter(|(_, seq)| !seq.independent_key.trim().is_empty())
                    .map(|(pos, seq)| OwnKey { pos, combo: seq.independent_key.clone() })
                    .collect()
            });
        match self.desktop.set_hotkey(&triggers, &own) {
            Ok(None) => {
                self.engine.log_cat(LogCat::Send, format!("global hotkey {:?} registered", cfg.hotkey));
                // Every sequence's own hotkey gets a line of its own, so the
                // log shows what the desktop actually bound.
                for key in &own {
                    let name = cfg
                        .configs
                        .get(cfg.active)
                        .and_then(|profile| profile.sequences.get(key.pos))
                        .map(|seq| seq.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("seq{}", key.pos + 1)))
                        .unwrap_or_else(|| format!("seq{}", key.pos + 1));
                    self.engine
                        .log_cat(LogCat::Send, format!("sequence {name}: independent hotkey {:?} registered", key.combo));
                }
            }
            Ok(Some(warning)) => self.engine.log_cat(LogCat::Send, warning),
            Err(err) => {
                self.engine.log(format!("ERROR: {err}"));
                self.error = Some(self.lang.err_hotkey_unavailable(&err));
            }
        }
        true
    }

    /// Switch between the dark and light theme and remember the choice.
    fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
        Theme::change(mode, None, cx);
        apply_accent(cx);
        self.log_ui(if dark { "theme: dark" } else { "theme: light" });
        let path = crate::theme_path();
        let saved = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, mode.name()));
        if let Err(err) = saved {
            self.engine.log(format!("could not remember the theme in {}: {err}", path.display()));
        }
        cx.notify();
    }

    /// Switch the interface language: reload the strings, re-annotate the
    /// input placeholders, and remember the pick for the next save.
    fn set_language(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.language == code {
            return;
        }
        self.language = code.to_string();
        self.lang = Lang::load(code);
        // The window title carries the localized name, so it moves with the
        // language (the toolkit gained a live title setter in gpui 0.3).
        window.set_window_title(&self.lang.window_title());
        let name = if code.trim().to_ascii_lowercase().starts_with("zh") { "Chinese" } else { "English" };
        self.log_ui(format!("interface language: {name}"));
        self.refresh_placeholders(window, cx);
        self.schedule_sync(cx);
        cx.notify();
    }

    /// Re-annotate every input with the current language's placeholder. The
    /// values are untouched; only the hint shown while a field is empty moves.
    fn refresh_placeholders(&self, window: &mut Window, cx: &mut Context<Self>) {
        let lang = self.lang.clone();
        let mut set = |state: &Entity<InputState>, placeholder: String| {
            state.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        };
        set(&self.window, lang.ph_window.clone());
        for (i, cf) in self.configs.iter().enumerate() {
            set(&cf.name, lang.config_name(i + 1));
            for (si, seq) in cf.seqs.iter().enumerate() {
                set(&seq.name, lang.sequence(si + 1));
                set(&seq.own, lang.ph_own_key.clone());
                for step in &seq.steps {
                    set(&step.key, lang.ph_step_key.clone());
                    set(&step.delay, lang.ph_delay.clone());
                    set(&step.hold, lang.ph_hold.clone());
                }
            }
        }
    }

    fn add_seq(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = &self.configs[self.active];
        if active.seqs.len() >= MAX_SEQUENCES {
            return;
        }
        let seq = SeqConfig {
            name: None,
            steps: vec![StepConfig { key: String::new(), wait: 0.5, hold: None, random_delay: 0.0 }],
            mode: SeqMode::Loop,
            independent_key: String::new(),
            off: false,
        };
        let form = self.new_seq(&seq, self.configs[self.active].seqs.len(), window, cx);
        self.configs[self.active].seqs.push(form);
        let label = self.active_config_label(cx);
        self.log_ui(format!("added a sequence to configuration {label}"));
        self.schedule_sync(cx);
        cx.notify();
    }

    fn add_step(&mut self, seq_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.configs[self.active].seqs.iter().any(|s| s.id == seq_id && s.steps.len() >= MAX_STEPS) {
            return;
        }
        let form = self.new_step(&StepConfig { key: String::new(), wait: 0.5, hold: None, random_delay: 0.0 }, window, cx);
        if let Some(seq) = self.configs[self.active].seqs.iter_mut().find(|s| s.id == seq_id) {
            seq.steps.push(form);
        }
        self.log_ui("added a step");
        self.schedule_sync(cx);
        cx.notify();
    }

    fn remove_seq(&mut self, seq_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let label = self.active_config_label(cx);
        self.configs[self.active].seqs.retain(|s| s.id != seq_id);
        // Removing shifts the positions of everything after it, so re-number
        // the placeholders of the sequences that are left.
        let lang = self.lang.clone();
        let mut set = |state: &Entity<InputState>, placeholder: String| {
            state.update(cx, |state, cx| state.set_placeholder(placeholder, window, cx));
        };
        for (i, seq) in self.configs[self.active].seqs.iter().enumerate() {
            set(&seq.name, lang.sequence(i + 1));
        }
        self.log_ui(format!("removed a sequence from configuration {label}"));
        self.schedule_sync(cx);
        cx.notify();
    }

    fn remove_step(&mut self, seq_id: usize, step_id: usize, cx: &mut Context<Self>) {
        if let Some(seq) = self.configs[self.active].seqs.iter_mut().find(|s| s.id == seq_id) {
            seq.steps.retain(|s| s.id != step_id);
        }
        self.log_ui("removed a step");
        self.schedule_sync(cx);
        cx.notify();
    }

    // ---- configurations ----------------------------------------------------

    /// A new, empty configuration becomes the selected tab.
    fn add_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let index = self.configs.len();
        let form = self.new_config_form(&ConfigProfile::default(), index, window, cx);
        self.configs.push(form);
        self.active = index;
        self.log_ui("added a configuration");
        self.schedule_sync(cx);
        cx.notify();
    }

    /// Drops a configuration; the last one stays, whatever happens.
    fn remove_config(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.configs.len() <= 1 {
            return;
        }
        let name = self.configs[index].name.read(cx).value().trim().to_string();
        let name = if name.is_empty() { self.lang.config_name(index + 1) } else { name };
        self.configs.remove(index);
        if self.active > self.configs.len() - 1 {
            self.active = self.configs.len() - 1;
        }
        self.log_ui(format!("removed configuration: {name}"));
        self.schedule_sync(cx);
        cx.notify();
    }

    /// Switching tabs switches what is sent, once the switch settles.
    fn select_config(&mut self, index: usize, cx: &mut Context<Self>) {
        let index = index.min(self.configs.len().saturating_sub(1));
        if self.active != index {
            self.active = index;
            let label = self.active_config_label(cx);
            self.log_ui(format!("selected configuration: {label}"));
            self.schedule_sync(cx);
            cx.notify();
        }
    }

    // ---- rendering ------------------------------------------------------------

    fn render_status(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let status = self.engine.status();
        let (label, detail, color): (String, String, Hsla) = match status {
            Status::Off => (self.lang.status_off.clone(), self.lang.status_off_detail.clone(), theme.muted_foreground),
            Status::Sending => (self.lang.status_on.clone(), self.lang.status_on_detail.clone(), theme.success),
            Status::Paused => (self.lang.status_paused.clone(), self.lang.status_paused_detail.clone(), theme.warning),
            Status::WaitingForFocus => (
                self.lang.status_waiting.clone(),
                self.lang.waiting_detail(&self.applied.window),
                theme.info,
            ),
        };
        let (label, detail, color) = if self.engine.has_device() {
            (label, detail, color)
        } else {
            (self.lang.status_no_input.clone(), self.lang.status_no_input_detail.clone(), theme.danger)
        };
        let mut hint = self.lang.toggle_hint(&self.applied.hotkey);
        // Which configuration is being sent, as the reference UI shows it.
        if let Some(profile) = self.applied.configs.get(self.applied.active) {
            let name = if profile.name.trim().is_empty() {
                self.lang.config_name(self.applied.active + 1)
            } else {
                profile.name.trim().to_string()
            };
            hint += &format!(" · {}", self.lang.active_config(&name));
        }
        let dark = theme.is_dark();
        let on = status != Status::Off;
        let toggle_label = if on { self.lang.btn_stop.clone() } else { self.lang.btn_start.clone() };
        // Language picker: the trigger shows the current choice in its own
        // script; the menu offers both, checked on the active one.
        let view = cx.entity();
        let is_zh = self.language.trim().to_ascii_lowercase().starts_with("zh");
        // Ghost's own hover is a faint accent wash that vanishes against the
        // status strip; paint the hover explicitly so it reads on any mode.
        let hover = if theme.is_dark() { theme.foreground.opacity(0.15) } else { theme.foreground.opacity(0.10) };
        let language = Button::new("language")
            .custom(ButtonCustomVariant::new(cx).hover(hover))
            .icon(IconName::Globe)
            .dropdown_caret(true)
            .label(if is_zh { "中文" } else { "English" })
            .dropdown_menu(move |menu, _, _| {
                menu.item(
                    PopupMenuItem::new("English")
                        .checked(!is_zh)
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                view.update(cx, move |this, ctx| this.set_language("en", window, ctx));
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new("中文")
                        .checked(is_zh)
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                view.update(cx, move |this, ctx| this.set_language("zh", window, ctx));
                            }
                        }),
                )
            });

        let narrow = width < 760.;
        let muted = theme.muted_foreground;
        let theme_icon = if dark { IconName::Sun } else { IconName::Moon };
        let tip: SharedString = toggle_label.into();

        let line = theme.border;
        // The config file: a cell in the header showing just the file name —
        // full paths get long and squeeze the header; the hover tooltip
        // carries the whole path, and a click opens the file picker.
        let path_text = self.path.display().to_string();
        let file_tip = self.lang.pick_config_tip(&path_text);
        let file_name = self
            .path
            .file_name()
            .map_or_else(|| path_text.clone(), |n| n.to_string_lossy().into_owned());
        let file_cell = div()
            .id("config-file")
            .h_flex()
            .items_center()
            .gap_2()
            .max_w(px(240.))
            .overflow_hidden()
            .cursor_pointer()
            .px_3()
            .border_l_1()
            .border_color(line)
            .hover(move |s| s.bg(hover))
            .tooltip(move |_, cx| cx.new(|_| TipText(file_tip.clone().into())).into())
            .on_click(cx.listener(|this, _, _, cx| this.pick_config(cx)))
            .child(div().flex_none().text_sm().child(IconName::FileText))
            .child(div().min_w(px(0.)).overflow_hidden().text_sm().text_color(muted).truncate().child(file_name));
        // The start / stop button is the logo glyph itself — no cell behind
        // it — so the glyph carries the state in its colour: the accent at
        // rest, danger while sending. The bolt is a hole, so whatever is
        // behind shows through and the mark reads on any background.
        let accent_color = accent(cx);
        // Hover tints the keycap itself — brighter on a dark theme, deeper
        // on a light one. A wash behind it is not an option: the mark is a
        // rounded keycap and any square wash would show its corners, and
        // the glyph fills the cell anyway, so a wash could not be seen.
        let base_color = if on { theme.danger } else { accent_color };
        let glyph_color = if self.toggle_hover {
            shade(base_color, if dark { 0.18 } else { -0.18 })
        } else {
            base_color
        };
        let toggle_view = cx.weak_entity();
        let toggle = div()
            .id("toggle")
            .h_flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(40.))
            .cursor_pointer()
            .on_hover(move |hovered, _, app| {
                let toggle_view = toggle_view.clone();
                let hovered = *hovered;
                toggle_view
                    .update(app, move |this, cx| {
                        if this.toggle_hover != hovered {
                            this.toggle_hover = hovered;
                            cx.notify();
                        }
                    })
                    .ok();
            })
            .child(
                svg()
                    .data(GLYPH_SVG.as_bytes())
                    .text_color(glyph_color)
                    // The viewBox is the keycap itself, so this is the
                    // keycap's size: the old K badge's whole 40 px cell.
                    .size(px(40.))
                    .flex_shrink_0(),
            )
            .tooltip(move |_, cx| cx.new(|_| TipText(tip.clone())).into())
            .on_click(cx.listener(|this, _, _, cx| {
                let was_on = this.engine.is_enabled();
                this.engine.toggle();
                this.log_ui(if was_on { "stopped sending" } else { "started sending" });
                cx.notify();
            }));

        // Status tag: a square, outlined label like the launcher's "BY …" tags.
        let pill = div()
            .h_flex()
            .items_center()
            .flex_none()
            .px_2()
            .py(px(2.))
            .border_1()
            .border_color(color.opacity(0.7))
            .text_color(color)
            .text_sm()
            .font_bold()
            .child(label);
        let info = div()
            .h_flex()
            .flex_1()
            .min_w(px(0.))
            .items_center()
            .gap_3()
            .px_4()
            .overflow_hidden()
            .child(pill)
            .child(
                div()
                    .v_flex()
                    .min_w(px(0.))
                    .overflow_hidden()
                    .child(div().text_sm().child(detail))
                    .when(!narrow, |this| this.child(div().text_xs().text_color(muted).child(hint))),
            );
        let cell = || div().h_flex().items_center().flex_none().px_3().border_l_1().border_color(line);

        div()
            .h_flex()
            .items_stretch()
            .border_b_1()
            .border_color(line)
            .child(div().h_flex().items_center().flex_none().px_4().py_3().border_r_1().border_color(line).child(toggle))
            .child(info)
            .child(file_cell)
            .child(cell().child(language))
            .child(
                cell().child(
                    Button::new("theme")
                        .custom(ButtonCustomVariant::new(cx).hover(hover))
                        .icon(theme_icon)
                        .tooltip(if dark { self.lang.btn_light_theme.as_str() } else { self.lang.btn_dark_theme.as_str() })
                        .on_click(cx.listener(move |this, _, _, cx| this.set_dark(!dark, cx))),
                ),
            )
    }

    /// Record what the user just did in the interface, in the UI colour lane
    /// of the log, so a session can be reconstructed afterwards.
    fn log_ui(&self, msg: impl Into<String>) {
        self.engine.log_cat(LogCat::Ui, msg);
    }

    /// The active configuration's name, or its numbered placeholder when the
    /// name is empty — what the user sees on the tab.
    fn active_config_label(&self, cx: &App) -> String {
        let name = self.configs[self.active].name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.lang.config_name(self.active + 1)
        } else {
            name
        }
    }

    /// The global hotkey's keyboard triggers as parsed combos: what an
    /// independent hotkey must not repeat. Empty when the field does not
    /// parse, which is an error of its own.
    fn global_combos(&self, cx: &App) -> Vec<keys::Combo> {
        let text = self.hotkey.read(cx).value().trim().to_string();
        keys::parse_triggers(&text)
            .map(|t| t.keyboard.iter().filter_map(|c| keys::parse_combo(c).ok()).collect())
            .unwrap_or_default()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let require_focus = self.require_focus;
        let line = cx.theme().border;
        let tint = accent(cx).opacity(0.07);
        // Fields frame themselves in red while they would stop the form from
        // applying, so the offending field points at itself instead of only
        // the footer complaining: the hotkey while it does not parse or
        // repeats a sequence's independent hotkey, the millisecond fields
        // while they hold anything but a non-negative number.
        let combos = self.global_combos(cx);
        let danger = cx.theme().danger;
        let hotkey_red = combos.is_empty()
            && !keys::parse_triggers(self.hotkey.read(cx).value().trim()).is_ok()
            || (!combos.is_empty()
                && self.configs[self.active].seqs.iter().any(|seq| {
                    let own = seq.own.read(cx).value().trim().to_string();
                    !own.is_empty() && keys::parse_own_key(&own).is_ok_and(|c| combos.contains(&c))
                }));
        let hold_red = !Self::num_ok(&self.hold.read(cx).value());
        let quick_red = !Self::num_ok(&self.quick_pause.read(cx).value());
        let double_red = !Self::num_ok(&self.double_click.read(cx).value());
        card(cx)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(IconName::Settings2)
                    .child(section_title(&self.lang.settings)),
            )
            .child(
                div()
                    .h_flex()
                    .flex_wrap()
                    .items_stretch()
                    // The cells' own right / bottom hairlines tuck under the
                    // section's border instead of doubling it.
                    .mr(px(-1.))
                    .mb(px(-1.))
                    // Every field wants ~260px; the grid wraps to as many
                    // columns as the window has room for.
                    // Three levels like every other cell: title row (with the
                    // focus toggle next to the title), input, description.
                    .child(field(0, 
                        div()
                            .v_flex()
                            .gap_1()
                            .child({
                                let tip: SharedString = self.lang.tip_target_window.clone().into();
                                let focus_tip: SharedString = self.lang.tip_only_when_focused.clone().into();
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap_3()
                                    .h(px(20.))
                                    .child(
                                        div()
                                            .id("target-window-label")
                                            .tooltip(move |_, cx| cx.new(|_| TipText(tip.clone())).into())
                                            .text_sm()
                                            .child(self.lang.target_window.clone()),
                                    )
                                    .child(
                                        div()
                                            .id("require-focus-row")
                                            .h_flex()
                                            .items_center()
                                            .gap_2()
                                            .tooltip(move |_, cx| cx.new(|_| TipText(focus_tip.clone())).into())
                                            .child(Switch::new("require-focus").small().checked(require_focus).color(accent(cx)).on_click(
                                                cx.listener(|this, on: &bool, _, cx| {
                                                    this.require_focus = *on;
                                                    this.schedule_sync(cx);
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(self.lang.only_when_focused.clone()),
                                            ),
                                    )
                            })
                            .child(Input::new(&self.window))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(self.lang.target_window_hint.clone())),
                        line,
                        tint,
                    ))
                    .child(field(
                        1,
                        labeled(
                            &self.lang.hotkey,
                            &self.lang.hotkey_hint,
                            &self.lang.tip_hotkey,
                            red_frame(hotkey_red, danger, Input::new(&self.hotkey).bordered(!hotkey_red)),
                            cx,
                        ),
                        line,
                        tint,
                    ))
                    .child(field(
                        2,
                        labeled(
                            &self.lang.default_hold,
                            &self.lang.default_hold_hint,
                            &self.lang.tip_default_hold,
                            red_frame(hold_red, danger, Input::new(&self.hold).bordered(!hold_red)),
                            cx,
                        ),
                        line,
                        tint,
                    ))
                    .child(field(
                        3,
                        labeled(
                            &self.lang.quick_pause,
                            &self.lang.quick_pause_hint,
                            &self.lang.tip_quick_pause,
                            red_frame(quick_red, danger, Input::new(&self.quick_pause).bordered(!quick_red)),
                            cx,
                        ),
                        line,
                        tint,
                    ))
                    .child(field(
                        4,
                        labeled(
                            &self.lang.double_click,
                            &self.lang.double_click_hint,
                            &self.lang.tip_double_click,
                            red_frame(double_red, danger, Input::new(&self.double_click).bordered(!double_red)),
                            cx,
                        ),
                        line,
                        tint,
                    ))
            )
    }

    fn render_seq(&self, seq: &SeqForm, pos: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let seq_id = seq.id;
        let mode = seq.mode;
        let muted = cx.theme().muted_foreground;
        // The switch is the sequence's on/off control: clicked here, or
        // pressed through its independent hotkey. Off means the whole card
        // grays out and the sequence does not run while sending is on.
        let on = self.engine.seq_on(pos);
        let off = !on;
        // The independent hotkey field frames itself in red while it does not
        // parse or repeats the global hotkey.
        let own_text = seq.own.read(cx).value().trim().to_string();
        let own_bad = !own_text.is_empty()
            && match keys::parse_own_key(&own_text) {
                Ok(combo) => self.global_combos(cx).contains(&combo),
                Err(_) => true,
            };
        let danger = cx.theme().danger;
        // Ghost buttons barely react on this dark base; wash them red.
        // Remove buttons: on hover the colours swap (dark on light, light on dark).
        let (inv_fg, inv_bg, inv_line) = (cx.theme().foreground, cx.theme().background, cx.theme().border);
        let inverted = move || {
            let (fg, bg) = (inv_fg, inv_bg);
            div().h(px(32.)).flex().items_center().justify_center().border_1().border_color(inv_line).text_color(fg).cursor_pointer()
                .hover(move |s| s.bg(fg).text_color(bg).border_color(fg))
        };
        let column = |text: String| div().text_xs().text_color(muted).child(text);

        // The mode picker: what the sequence does while sending is on.
        let view = cx.entity();
        let loop_label = self.lang.mode_loop.clone();
        let hold_label = self.lang.mode_hold.clone();
        let mode_menu = Button::new(("seq-mode", seq_id))
            // The caret at the end is what makes it read as a dropdown
            // rather than a plain button.
            .dropdown_caret(true)
            .label(if mode == SeqMode::Hold { hold_label.as_str() } else { loop_label.as_str() })
            .disabled(off)
            .tooltip(self.lang.tip_hold_key.as_str())
            .dropdown_menu(move |menu, _, _| {
                menu.item(
                    PopupMenuItem::new(loop_label.clone())
                        .checked(mode == SeqMode::Loop)
                        .on_click({
                            let view = view.clone();
                            move |_, _, cx| view.update(cx, move |this, cx| this.set_seq_mode(seq_id, SeqMode::Loop, cx))
                        }),
                )
                .item(
                    PopupMenuItem::new(hold_label.clone())
                        .checked(mode == SeqMode::Hold)
                        .on_click({
                            let view = view.clone();
                            move |_, _, cx| view.update(cx, move |this, cx| this.set_seq_mode(seq_id, SeqMode::Hold, cx))
                        }),
                )
            });

        // A looping sequence is a table of steps; a holding one is a single
        // key with no timings at all.
        let body = if mode == SeqMode::Hold {
            let mut body = div()
                .v_flex()
                .gap_2()
                .child(div().h_flex().gap_2().child(column(self.lang.col_key.clone()).flex_1()).child(div().w(px(40.))));
            if let Some(step) = seq.steps.first() {
                // A holding sequence's single key: one key or mouse button,
                // nothing else.
                let key_ok = keys::hold_combo(step.key.read(cx).value().trim()).is_ok();
                body = body.child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(div().flex_1().child(red_frame(
                            !key_ok,
                            danger,
                            Input::new(&step.key).disabled(off).bordered(!key_ok),
                        )))
                        .child(div().w(px(40.))),
                );
            }
            body.child(div().text_xs().text_color(muted).child(self.lang.hold_hint.clone()))
        } else {
            let mut steps = div().v_flex().gap_2().child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(column(self.lang.col_key.clone()).flex_1())
                    .child(column(self.lang.col_wait.clone()).w(px(120.)))
                    .child(column(self.lang.col_hold.clone()).w(px(120.)))
                    .child(column(self.lang.col_delay.clone()).w(px(120.)))
                    .child(div().w(px(40.))),
            );
            for step in &seq.steps {
                let step_id = step.id;
                // Each cell frames itself in red while it would stop the form
                // from applying: an unparseable key, a wait that is not a
                // number, a hold or random delay that is neither empty nor a
                // non-negative number.
                let key_ok = keys::parse_combo(step.key.read(cx).value().trim()).is_ok();
                let wait_ok = Self::num_ok(&step.wait.read(cx).value());
                let hold_text = step.hold.read(cx).value();
                let hold_ok = hold_text.trim().is_empty() || Self::num_ok(&hold_text);
                let delay_text = step.delay.read(cx).value();
                let delay_ok = delay_text.trim().is_empty() || Self::num_ok(&delay_text);
                steps = steps.child(
                    div()
                        .id(("step", step_id))
                        .h_flex()
                        .gap_2()
                        .child(div().flex_1().child(red_frame(
                            !key_ok,
                            danger,
                            Input::new(&step.key).disabled(off).bordered(!key_ok),
                        )))
                        .child(div().w(px(120.)).child(red_frame(
                            !wait_ok,
                            danger,
                            Input::new(&step.wait).disabled(off).bordered(!wait_ok),
                        )))
                        .child(div().w(px(120.)).child(red_frame(
                            !hold_ok,
                            danger,
                            Input::new(&step.hold).disabled(off).bordered(!hold_ok),
                        )))
                        .child(div().w(px(120.)).child(red_frame(
                            !delay_ok,
                            danger,
                            Input::new(&step.delay).disabled(off).bordered(!delay_ok),
                        )))
                        .child(
                            inverted()
                                .id(("remove-step", step_id))
                                .w(px(40.))
                                .tooltip({
                                    let tip: SharedString = self.lang.remove_step.clone().into();
                                    move |_, cx| cx.new(|_| TipText(tip.clone())).into()
                                })
                                .child("✕")
                                .when(!off, |d| d.on_click(cx.listener(move |this, _, _, cx| this.remove_step(seq_id, step_id, cx)))),
                        ),
                );
            }
            steps
        };

        // A well inside the panel: outlined on the same surface, so the
        // sequence reads as a box within the section rather than another
        // floating colour block.
        div()
            .v_flex()
            .gap_3()
            .p_5()
            .border_b_1()
            .border_color(cx.theme().border)
            .id(("seq", seq_id))
            .w_full()
            // A switched-off sequence reads as a disabled card: washed out,
            // with everything in it disabled but the dot.
            .when(off, |d| d.opacity(0.55))
            .hover({
                let tint = accent(cx).opacity(0.07);
                move |s| s.bg(tint)
            })
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Switch::new(("seq-on", seq_id))
                            .small()
                            .checked(on)
                            .color(accent(cx))
                            .tooltip(self.lang.dot_tip.as_str())
                            .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                this.engine.toggle_own(pos);
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().min_w(px(80.)).max_w(px(240.)).child(Input::new(&seq.name).disabled(off)))
                    .child(mode_menu)
                    .child(
                        div().h_flex().items_center().gap_2().child(
                            // No label beside the field: its placeholder says
                            // what goes in here, and once a key is typed the
                            // key is all there is to see.
                            div()
                                .w(px(150.))
                                .id(("own-key", seq_id))
                                .tooltip({
                                    let tip: SharedString = self.lang.tip_own_key.clone().into();
                                    move |_, cx| cx.new(|_| TipText(tip.clone())).into()
                                })
                                .child(red_frame(own_bad, danger, Input::new(&seq.own).disabled(off).bordered(!own_bad))),
                        ),
                    )
                    .child(div().flex_1())
                    .child(
                        inverted()
                            .id(("remove-seq", seq_id))
                            .px_3()
                            .child(SharedString::from(self.lang.remove.clone()))
                            .when(!off, |d| d.on_click(cx.listener(move |this, _, window, cx| this.remove_seq(seq_id, window, cx)))),
                    ),
            )
            .child(body)
            .when(mode == SeqMode::Loop, |this| {
                this.child(
                    div().h_flex().child(
                        Button::new(("add-step", seq_id))
                            .small()
                            .label(self.lang.add_step.as_str())
                            .disabled(off || seq.steps.len() >= MAX_STEPS)
                            .tooltip(self.lang.max_steps().as_str())
                            .on_click(cx.listener(move |this, _, window, cx| this.add_step(seq_id, window, cx))),
                    ),
                )
            })
    }

    /// The strip at the bottom: something went wrong, or the file on disk
    /// was written by a different version of the program. There are no
    /// buttons any more — the form is applied and saved by itself — and the
    /// config path moved to the header, so when there is nothing to say the
    /// strip is not drawn at all.
    fn render_footer(&self, live: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let message: Option<(SharedString, Hsla)> = match live.or(self.error.as_deref()) {
            Some(err) => Some((err.to_string().into(), theme.danger)),
            // The file on disk carries a marker this program does not
            // know: say so, but keep working with it.
            None if self.file_version != CONFIG_VERSION => Some((
                self.lang
                    .version_warning(&self.file_version, CONFIG_VERSION)
                    .into(),
                theme.warning,
            )),
            None => None,
        };
        match message {
            Some((message, color)) => div()
                .h_flex()
                .gap_2()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(theme.border)
                .child(div().flex_1().text_sm().text_color(color).child(message)),
            None => div(),
        }
    }

    /// The log module at the bottom: a thin bar with the expand/collapse
    /// button and the follow checkbox. While expanded, the panel docks to
    /// the bottom of the window and floats over the content instead of
    /// taking layout space, so the rest of the window keeps its size — and
    /// occludes it, so wheel events over the panel scroll the log alone
    /// while clicks and hovers stay on it. Entries read oldest first;
    /// while following — or right after the module was opened — the view
    /// is kept pinned to the newest entry.
    fn render_log(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let lines = self.engine.log_lines();
        let count = self.engine.log_count();
        let fresh = count != self.log_seen;
        self.log_seen = count;
        if self.log_open && (std::mem::take(&mut self.log_jump) || (self.log_follow && fresh)) {
            self.log_scroll.scroll_to_bottom();
        }

        // A ghost button hovers with the accent colour, which in dark mode
        // is the very same neutral-800 the log bar is painted with — the
        // hover would blend into the bar and stay invisible. Paint the
        // hover explicitly instead: the accent tint in light mode (what
        // ghost does), a wash of the foreground colour in dark mode.
        let hover = if theme.is_dark() { theme.foreground.opacity(0.15) } else { theme.accent };
        let toggle = Button::new("log-toggle")
            .custom(ButtonCustomVariant::new(cx).hover(hover))
            .small()
            .icon(if self.log_open { IconName::ChevronUp } else { IconName::ChevronDown })
            .label(self.lang.log.as_str())
            .tooltip(if self.log_open { self.lang.log_collapse.as_str() } else { self.lang.log_expand.as_str() })
            .on_click(cx.listener(|this, _, _, cx| {
                this.log_open = !this.log_open;
                this.log_jump = true; // pin to the bottom once it is open
                cx.notify();
            }));
        let follow = Checkbox::new("log-follow")
            .small()
            .checked(self.log_follow)
            .label(self.lang.log_follow.as_str())
            .tooltip(self.lang.log_follow_tooltip.as_str())
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.log_follow = *on;
                if *on {
                    this.log_jump = true; // catch up with what arrived while not following
                }
                cx.notify();
            }));

        let mut module = div()
            .v_flex()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .bg(theme.secondary)
                    .child(toggle)
                    .child(follow),
            );
        if self.log_open {
            // Dock the panel to the bottom of the window and let it float
            // over the content below instead of taking layout space: the
            // bar sits on top of the panel, the entries beneath it, and
            // nothing else in the window is squeezed around it.
            //
            // `occlude` drops every hitbox painted behind the panel — the
            // body and footer areas above — from the hit test, so the wheel
            // over the log scrolls the log alone, and clicks and hovers
            // stay on the panel instead of leaking to what it covers.
            let entries = div()
                .id("log")
                .h(px(160.))
                .overflow_y_scroll()
                .track_scroll(&self.log_scroll)
                .px_4()
                .py_2()
                .bg(theme.secondary)
                .text_xs()
                .children(lines.into_iter().enumerate().map(|(i, (stamp, cat, msg))| {
                    // The category tag, in the lane's colour, so the kind of
                    // event jumps out before the message is read.
                    let color = match cat {
                        LogCat::Ui => theme.info,
                        LogCat::Send => theme.success,
                        LogCat::Window => theme.warning,
                        LogCat::System => theme.muted_foreground,
                    };
                    div()
                        .h_flex()
                        .gap_2()
                        .child(div().text_color(theme.muted_foreground).child(stamp))
                        .child(div().text_color(color).font_semibold().w(px(44.)).child(cat.label()))
                        // Each line is its own selection participant, in
                        // reading order via `document_order`, so a drag can
                        // span several lines and copies them top to bottom.
                        // The wrapper shows the text cursor over the line.
                        .child(
                            div()
                                .flex_1()
                                .cursor_text()
                                .child(SelectableText::new(("log-line", i), msg).document_order(i as u64)),
                        )
                }));
            module = module
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .occlude()
                .child(
                    div()
                        .relative()
                        .child(entries)
                        // Always-visible scrollbar pinned to the entries
                        // viewport: a sibling of the scroll area rather than
                        // a child of it, so scrolling never carries the bar
                        // away. `viewport_from_layout` measures it against
                        // this wrapper instead of the scroll handle.
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(
                                    Scrollbar::vertical(&self.log_scroll)
                                        .id("log-scrollbar")
                                        .mode(ScrollbarMode::Always)
                                        .viewport_from_layout(),
                                ),
                        ),
                );
        }
        module
    }
}

/// A section surface: an outlined panel on the app's base colour. The
/// lines carry the structure instead of colour blocks — every region is
/// visibly a box, and what is inside it visibly belongs to it.
fn card(cx: &App) -> gpui_kit::Div {
    div().v_flex().w_full().border_b_1().border_color(cx.theme().border).overflow_hidden()
}

/// The configurable accent colour (`theme_color` in the config).
pub struct Accent(pub Hsla);
impl gpui_kit::Global for Accent {}

/// "#F07A1E" / "F07A1E" -> a colour.
fn parse_hex(text: &str) -> Option<Hsla> {
    let t = text.trim().trim_start_matches('#');
    if t.len() != 6 {
        return None;
    }
    u32::from_str_radix(t, 16).ok().map(|v| gpui_kit::rgb(v).into())
}

/// Install the accent colour from the config (falls back to the default blue).
pub fn set_accent(text: &str, cx: &mut App) {
    let color = parse_hex(text).or_else(|| parse_hex("#2F7BFF")).unwrap();
    if text.trim().is_empty() || parse_hex(text).is_none() {
        eprintln!("keysender: theme_color {text:?} is not a #RRGGBB colour; using the default");
    }
    cx.set_global(Accent(color));
}

fn accent(cx: &App) -> Hsla {
    cx.try_global::<Accent>().map_or_else(|| parse_hex("#2F7BFF").unwrap(), |a| a.0)
}



/// A slightly lighter / darker shade, for hover states.
fn shade(mut c: Hsla, by: f32) -> Hsla {
    c.l = (c.l + by).clamp(0., 1.);
    c
}

/// The theme colours, sampled from the ArtCraft launcher: one flat
/// near-black base (#121316), hairlines (#333436), near-white text, a warm
/// grey for secondary text, white as the primary action and a soft blue for
/// highlights. Applied over the stock theme after every light/dark switch
/// (a switch reloads the theme and drops the override). Light mode keeps the
/// stock palette with a blue accent.
pub fn apply_accent(cx: &mut App) {
    fn hex(v: u32) -> Hsla {
        gpui_kit::rgb(v).into()
    }
    let accent = accent(cx);
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        if theme.mode.is_dark() {
            c.background = hex(0x121316);
            c.foreground = hex(0xF1F1F1);
            c.border = hex(0x333436);
            c.input = hex(0x2C2D30);
            c.muted = hex(0x1B1C20);
            c.muted_foreground = hex(0x8A8886);
            c.secondary = hex(0x17181B);
            c.secondary_hover = hex(0x1F2024);
            c.secondary_active = hex(0x27282C);
            c.secondary_foreground = hex(0xF1F1F1);
            c.accent = hex(0x1F2024);
            c.accent_foreground = hex(0xF1F1F1);
            c.popover = hex(0x17181B);
            c.popover_foreground = hex(0xF1F1F1);
            c.primary = hex(0xFFFFFF);
            c.primary_hover = hex(0xE4E4E4);
            c.primary_active = hex(0xCFCFCF);
            c.primary_foreground = hex(0x121316);
            c.button = hex(0x121316);
            c.button_hover = hex(0x1F2024);
            c.button_active = hex(0x27282C);
            c.button_foreground = hex(0xF1F1F1);
            c.ring = accent;
            c.info = hex(0x73A9FD);
            c.success = hex(0x3DD68C);
            c.warning = hex(0xF07A1E);
            c.danger = hex(0xF2435F);
            c.danger_hover = hex(0xD93A55);
            c.danger_active = hex(0xBF3249);
            c.window_border = hex(0x333436);
        } else {
            // Mirror of the dark palette: the primary action is near-black
            // (white in dark mode) and the accent stays a highlight.
            c.background = hex(0xF2F1EE);
            c.foreground = hex(0x101014);
            c.border = hex(0xCECDCB);
            c.input = hex(0xCECDCB);
            c.muted = hex(0xE9E8E4);
            c.muted_foreground = hex(0x7C7B7D);
            c.secondary = hex(0xEAE9E5);
            c.secondary_hover = hex(0xE2E1DC);
            c.secondary_active = hex(0xD8D7D2);
            c.secondary_foreground = hex(0x101014);
            c.accent = hex(0xE6E5E0);
            c.accent_foreground = hex(0x101014);
            c.popover = hex(0xF2F1EE);
            c.popover_foreground = hex(0x101014);
            c.info = hex(0x1D4FD8);
            c.success = hex(0x1E7A3C);
            c.warning = hex(0xB5530F);
            c.danger = hex(0xD42A47);
            c.danger_hover = hex(0xB8223D);
            c.danger_active = hex(0x9E1D35);
            c.window_border = hex(0xCECDCB);
            c.button = hex(0xF2F1EE);
            c.button_hover = hex(0xE9E8E4);
            c.button_active = hex(0xE1E0DB);
            c.button_foreground = hex(0x101014);
            c.primary = hex(0x101014);
            c.primary_hover = hex(0x2A2B2E);
            c.primary_active = hex(0x3A3B3E);
            c.primary_foreground = hex(0xF2F1EE);
            c.ring = accent;
        }
        // Square corners on every library control (buttons, inputs, menus).
        theme.radius = px(0.);
        theme.radius_lg = px(0.);
    });
}

/// One cell of the settings grid: grows to fill its row, wraps when the
/// window is narrow, and is divided from its neighbours by hairlines.
fn field(n: usize, inner: gpui_kit::Div, line: Hsla, tint: Hsla) -> gpui_kit::Stateful<gpui_kit::Div> {
    inner.id(("cell", n)).hover(move |s| s.bg(tint)).flex_1().flex_basis(px(400.)).min_w(px(260.)).p_4().border_r_1().border_b_1().border_color(line)
}

fn section_title(text: impl Into<SharedString>) -> impl IntoElement {
    let text: SharedString = text.into();
    div().font_semibold().child(text)
}

/// A form field: label on top, the control, a short hint underneath. The
/// hint stays brief enough for every language; the full mechanism lives in
/// the label's hover tooltip ([`TipText`]).
fn labeled(
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
    tip: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> gpui_kit::Div {
    let label: SharedString = label.into();
    let hint: SharedString = hint.into();
    let tip: SharedString = tip.into();
    div()
        .v_flex()
        .gap_1()
        .child(
            div()
                .id(label.clone())
                .tooltip(move |_, cx| cx.new(|_| TipText(tip.clone())).into())
                .child(div().h(px(20.)).text_sm().child(label)),
        )
        .child(control)
        .child(div().text_xs().text_color(cx.theme().muted_foreground).child(hint))
}

/// An input inside a red frame while `red`: a conflicting hotkey field
/// points at itself. The input drops its own border so only the red frame
/// shows around it.
fn red_frame(red: bool, color: Hsla, inner: impl IntoElement) -> AnyElement {
    if red {
        div().border_1().border_color(color).rounded_sm().p(px(1.)).child(inner).into_any_element()
    } else {
        inner.into_any_element()
    }
}

/// The bubble a field's tooltip shows: the mechanism's full explanation,
/// which the brief hint under the label cannot carry.
struct TipText(SharedString);

impl Render for TipText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        // gpui puts a tooltip 1px from the pointer, so the cursor sits on top
        // of its first line. A transparent margin on the top / left pushes the
        // visible bubble out from under the cursor.
        div().pt(px(18.)).pl(px(12.)).child(
        div()
            .px_2()
            .py_1()
            .max_w(px(300.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            // The tooltip layer does not inherit the theme's default text
            // colour, so name the popover's own foreground: dark text on the
            // light bubble, light text on the dark one.
            .text_color(theme.popover_foreground)
            .child(div().text_sm().child(self.0.clone())),
        )
    }
}

impl Render for KeysenderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A file the picker returned arrives from a worker thread; load it
        // here, where the window is at hand, before the form is read this
        // frame so the new contents show right away.
        if let Some(picked) = self.pending_pick.take() {
            self.load_picked(picked, window, cx);
        }
        // The form is validated every frame; an error shows right away, so
        // a bad key or a negative duration is pointed at as it is typed.
        let form = self.read_form(cx);
        let live_error = form.as_ref().err().cloned();
        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        // Keep the live window size current; a resize re-renders, and the
        // close handler in `new` saves whatever the last render saw.
        let size = window.bounds().size;
        self.window_size.set((size.width.into(), size.height.into()));

        // Configuration tabs: one per configuration, the selected one
        // holding the sequences below. Tabs are plain labels — click to
        // select, hover to light up, ✕ to remove — and the name is edited
        // in the field on the section title row, which saves the little
        // in-tab input from stealing clicks and squeezing long names.
        //
        // The strip is built by hand instead of with the component's TabBar:
        // a tab pads its content inside its own box and clips children to
        // that box, so an effect painted from inside the tab could never
        // reach the tab's edges. Here the cell *is* the effect's box, so
        // the hover tint covers the whole tab header, padding included.
        let active = self.active.min(self.configs.len().saturating_sub(1));
        // The tab cells, laid out on the single scrolling line below.
        // `flex_none` keeps them at their natural width inside the line
        // instead of letting them squeeze when the strip overflows.
        let tab_count = self.configs.len();
        let accent_color = accent(cx);
        let (tab_bg, tab_fg): (Hsla, Hsla) = if cx.theme().is_dark() {
            (gpui_kit::rgb(0x2A2B2F).into(), cx.theme().foreground)
        } else {
            (gpui_kit::rgb(0xE1E0DB).into(), cx.theme().foreground)
        };
        let tabs = self.configs.iter().enumerate().map(|(i, cfg)| {
                let cfg_id = cfg.id;
                let name = cfg.name.read(cx).value().trim().to_string();
                let label = if name.is_empty() { self.lang.config_name(i + 1) } else { name };
                let is_active = i == active;
                div()
                    // `.id` makes the cell stateful, which is what carries
                    // the fluent `on_click`.
                    .id(("cfg-tab", cfg_id))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .pl_4()
                    .pr_2()
                    .py_2()
                    // Square, hairline-divided segments like the ArtCraft
                    // launcher: the selected one is lifted a shade and
                    // underlined in the accent (the rule is reserved on
                    // every tab so selecting never shifts the row).
                    .when(i + 1 < tab_count, |this| this.border_r_1())
                    .border_color(theme.border)
                    .cursor_pointer()
                    .relative()
                    .when(is_active, |this| {
                        this.bg(tab_bg).text_color(tab_fg).font_semibold().child(
                            div().absolute().top_0().left_0().right_0().h(px(3.)).bg(accent_color),
                        )
                    })
                    .when(!is_active, |this| {
                        this.text_color(theme.muted_foreground).hover(|style| {
                            style.bg(theme.foreground.opacity(0.08)).text_color(theme.foreground)
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.select_config(i, cx);
                    }))
                    .child(label)
                    .child({
                        let can_remove = self.configs.len() > 1;
                        let x_color = if is_active { tab_fg } else { theme.muted_foreground };
                        let (hover_bg, hover_fg) = if is_active { (tab_fg, tab_bg) } else { (theme.foreground, theme.background) };
                        let x_line = theme.border;
                        div()
                            .id(("remove-config", cfg_id))
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            // The active tab is semibold, and the fallback
                            // face of ✕ has no bold cut — inheriting the
                            // weight would leave the glyph blank, so the box
                            // resets to normal weight like every other ✕.
                            .font_weight(FontWeight(400.0))
                            .border_1()
                            .border_color(x_line)
                            .text_color(x_color)
                            .when(!can_remove, |this| this.opacity(0.35))
                            .when(can_remove, |this| this.cursor_pointer().hover(move |s| s.bg(hover_bg).text_color(hover_fg).border_color(hover_bg)))
                            .tooltip({
                                let tip: SharedString = if can_remove { self.lang.remove_config.clone().into() } else { self.lang.last_config.clone().into() };
                                move |_, cx| cx.new(|_| TipText(tip.clone())).into()
                            })
                            .child("✕")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.configs.len() > 1 {
                                    this.remove_config(i, cx);
                                }
                            }))
                    })
        });
        // One card holds the tabs and the sequences they configure: the
        // header row above a hairline, the sequence wells below it. Tab
        // strip and content read as a single component, the way a tab
        // component should.
        let header = div()
            .h_flex()
            .items_center()
            .gap_2()
            .px_5()
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            // The strip is one line that scrolls sideways once the
            // configurations outgrow the header — the wheel over it moves
            // it horizontally — so a long list of tabs never eats the
            // window's height and the rename field and the add button
            // beside it stay in view at all times.
            .child(
                // Stateful so the overflow setters (and the wheel scroll
                // they enable) are in scope for the strip.
                div()
                    .id("cfg-strip")
                    .flex_1()
                    .overflow_x_scroll()
                    .h_flex()
                    .items_center()
                    .child(div().h_flex().flex_none().border_1().border_color(theme.border).children(tabs)),
            )
            .child(div().w(px(160.)).child(Input::new(&self.configs[active].name)))
            .child(
                Button::new("add-config")
                    .label(self.lang.add_config.as_str())
                    .on_click(cx.listener(|this, _, window, cx| this.add_config(window, cx))),
            );

        let mut content = div().v_flex();
        if self.configs[active].seqs.is_empty() {
            content = content.child(
                div()
                    .p_5()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.lang.no_sequences.clone()),
            );
        }
        for (pos, seq) in self.configs[active].seqs.iter().enumerate() {
            content = content.child(self.render_seq(seq, pos, cx));
        }
        content = content.child(
            div().h_flex().w_full().p_5().child(
                Button::new("add-seq")
                    .small()
                    .label(self.lang.add_sequence.as_str())
                    .disabled(self.configs[active].seqs.len() >= MAX_SEQUENCES)
                    .tooltip(self.lang.max_sequences().as_str())
                    .on_click(cx.listener(|this, _, window, cx| this.add_seq(window, cx))),
            ),
        );

        // The sections live in one hairline-bordered box, inset from the
        // window edges like the launcher's card grid.
        let body = div().v_flex().w_full().px_5().py_5().child(
            div()
                .v_flex()
                .w_full()
                .border_1()
                .border_color(cx.theme().border)
                .overflow_hidden()
                .child(self.render_settings(cx))
                .child(card(cx).border_b_0().child(header).child(content)),
        );

        div()
            .v_flex()
            .size_full()
            // The positioning context for the expanded log panel, which
            // floats over the content instead of taking layout space.
            .relative()
            .bg(background)
            .text_color(foreground)
            // A press no control consumed drops focus from a text field,
            // the way a browser blurs on an outside click: controls that
            // take a press for themselves (an input focusing, a button)
            // `prevent_default`, so their ring only survives a click
            // that was actually meant for them.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                if !window.default_prevented() {
                    window.blur(cx);
                }
            })
            // Paints the log's text selection (handles, copy plumbing);
            // the runs themselves live in the log panel below.
            .child(TextSelectionLayer)
            .child(self.render_status(size.width.into(), cx))
            .child(div().id("body").flex_1().overflow_y_scroll().child(body))
            .child(self.render_footer(live_error.as_deref(), cx))
            .child(self.render_log(cx))
    }
}
