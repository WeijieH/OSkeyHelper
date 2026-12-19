//! The TOML config (same format as the Python keysender) and its validated,
//! ready-to-run form, [`Profile`].

use std::path::Path;

use serde::Deserialize;

use crate::platform::KeyCode;

use crate::keys::{self, Combo};

pub const DEFAULT_HOLD: f64 = 0.03;
/// The accent colour a config without `theme_color` gets, and the one the
/// interface falls back to when the field holds something unparseable.
pub const DEFAULT_THEME_COLOR: &str = "#2F7BFF";
/// How many sequences the interface lets you add.
pub const MAX_SEQUENCES: usize = 6;
/// How many steps a single sequence may have.
pub const MAX_STEPS: usize = 10;
/// The config format marker saved files carry: the program's own version,
/// taken from the crate, so file and program always tell the same story. A
/// file whose marker differs (or that has none, written before versioning
/// existed) still loads — the interface just says so — so an old or new file
/// never breaks the program.
pub const CONFIG_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "RawConfig")]
pub struct Config {
    /// The hotkey that toggles sending: one or more triggers in parallel,
    /// `F3|F9|mouse4`. Keyboard triggers become KWin shortcuts, mouse ones
    /// are watched on the physical mice.
    pub hotkey: String,
    /// Substring of the target window's title or class / app id.
    pub window: String,
    /// Only send while that window is focused.
    pub require_focus: bool,
    /// Default seconds a key/button stays pressed.
    pub hold: f64,
    /// Seconds to pause after a left double click; 0 = off.
    pub quick_pause: f64,
    /// Max seconds between the two clicks.
    pub double_click: f64,
    /// UI language: "en" (default) or "zh"; see `lang/` for the strings.
    #[serde(default = "default_language")]
    pub language: String,
    /// The accent colour of the GUI as a hex string ("#F07A1E"): the K
    /// button, the selected tab's bar and the hover tint of a sequence.
    #[serde(default = "default_theme_color")]
    pub theme_color: String,
    /// Window size the GUI reopens at; saved when the window closes.
    #[serde(default = "default_window_width")]
    pub window_width: f64,
    #[serde(default = "default_window_height")]
    pub window_height: f64,
    /// The named configurations. The active one — `active` — is what gets
    /// compiled and sent. Never empty after loading: a file written by the
    /// Python keysender (plain `[[keys]]`, no `[[configs]]`) becomes a
    /// single, nameless profile.
    pub configs: Vec<ConfigProfile>,
    /// Index into `configs` of the configuration that is sent.
    pub active: usize,
}

/// One named configuration: a tab's worth of sequences.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ConfigProfile {
    /// Shown on the configuration's tab; empty falls back to a numbered
    /// name in the interface.
    pub name: String,
    /// The configuration's sequences; `[[configs.keys]]` in the file.
    #[serde(rename = "keys")]
    pub sequences: Vec<SeqConfig>,
}

/// The file as written: the globals, the Python-style top-level `[[keys]]`,
/// and the GUI's `[[configs]]` plus `active`. Converting folds the first
/// two shapes into one list of named profiles.
#[derive(Deserialize)]
#[serde(default)]
struct RawConfig {
    /// The program version the file was written with; empty = no marker
    /// (legacy). The field-level default matters: the container-level one
    /// above would fill a missing marker from [`RawConfig::default`], which
    /// carries the current version and would hide legacy files.
    #[serde(default)]
    version: String,
    hotkey: String,
    window: String,
    require_focus: bool,
    hold: f64,
    quick_pause: f64,
    double_click: f64,
    language: String,
    theme_color: String,
    window_width: f64,
    window_height: f64,
    #[serde(rename = "keys")]
    keys: Vec<SeqConfig>,
    configs: Vec<ConfigProfile>,
    active: usize,
}

impl Default for RawConfig {
    fn default() -> Self {
        let c = Config::default();
        Self {
            version: CONFIG_VERSION.to_string(),
            hotkey: c.hotkey,
            window: c.window,
            require_focus: c.require_focus,
            hold: c.hold,
            quick_pause: c.quick_pause,
            double_click: c.double_click,
            language: c.language,
            theme_color: c.theme_color,
            window_width: c.window_width,
            window_height: c.window_height,
            // Empty on purpose: the fallback that folds the top-level
            // [[keys]] into one profile only runs when `configs` is missing
            // or empty, and `Config::default()`'s placeholder profile would
            // make it look present.
            keys: Vec::new(),
            configs: Vec::new(),
            active: 0,
        }
    }
}

impl From<RawConfig> for Config {
    fn from(raw: RawConfig) -> Self {
        let mut configs = raw.configs;
        if configs.is_empty() {
            // A Python-keysender file: the top-level [[keys]] is the whole
            // configuration, and it has no name.
            configs.push(ConfigProfile { name: String::new(), sequences: raw.keys });
        }
        let active = raw.active.min(configs.len() - 1);
        Config {
            hotkey: raw.hotkey,
            window: raw.window,
            require_focus: raw.require_focus,
            hold: raw.hold,
            quick_pause: raw.quick_pause,
            double_click: raw.double_click,
            language: raw.language,
            theme_color: raw.theme_color,
            window_width: raw.window_width,
            window_height: raw.window_height,
            configs,
            active,
        }
    }
}
fn default_language() -> String {
    "en".into()
}

fn default_theme_color() -> String {
    DEFAULT_THEME_COLOR.into()
}

fn default_window_width() -> f64 {
    760.0
}

fn default_window_height() -> f64 {
    900.0
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "F9".into(),
            window: String::new(),
            require_focus: true,
            hold: DEFAULT_HOLD,
            quick_pause: 0.0,
            double_click: 0.3,
            language: default_language(),
            theme_color: default_theme_color(),
            window_width: default_window_width(),
            window_height: default_window_height(),
            configs: vec![ConfigProfile::default()],
            active: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "RawSeq")]
pub struct SeqConfig {
    pub name: Option<String>,
    pub steps: Vec<StepConfig>,
    /// What the sequence does while sending is on; absent = [`SeqMode::Loop`].
    pub mode: SeqMode,
    /// The sequence's own hotkey as written ("F5"), empty for none. It is a
    /// secondary switch: the sequence still follows the global hotkey, but
    /// while sending is on this key (or a click on its dot) switches the
    /// sequence off and back on. It must not repeat the global hotkey; two
    /// sequences may share one.
    pub independent_key: String,
    /// The sequence is switched off: it does not run while sending is on,
    /// until switched back on. Saved, so a switched-off sequence stays off
    /// across sessions.
    pub off: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StepConfig {
    pub key: String,
    /// Seconds to wait after this step before the next one.
    pub wait: f64,
    /// Seconds to hold the key down; `None` = the config-wide default.
    pub hold: Option<f64>,
    /// Before the step fires, wait a fresh random number of seconds in
    /// `[0, random_delay]`; 0 = off. Re-drawn on every trigger, so the
    /// sequence never fires at perfectly even intervals.
    pub random_delay: f64,
}

/// A `[[keys]]` block as written: either `steps = [...]`, or the one-step
/// shorthand `key = "1", interval = 0.5`.
#[derive(Deserialize)]
struct RawSeq {
    name: Option<String>,
    steps: Option<Vec<RawStep>>,
    #[serde(default)]
    mode: Option<SeqMode>,
    #[serde(default)]
    independent_key: String,
    #[serde(default)]
    off: bool,
    #[serde(flatten)]
    single: RawStep,
}

#[derive(Deserialize)]
struct RawStep {
    key: Option<String>,
    wait: Option<f64>,
    interval: Option<f64>,
    hold: Option<f64>,
    random_delay: Option<f64>,
}

impl From<RawStep> for StepConfig {
    fn from(r: RawStep) -> Self {
        StepConfig {
            key: r.key.unwrap_or_default(),
            wait: r.wait.or(r.interval).unwrap_or(0.0),
            hold: r.hold,
            random_delay: r.random_delay.unwrap_or(0.0),
        }
    }
}

impl From<RawSeq> for SeqConfig {
    fn from(r: RawSeq) -> Self {
        let steps = match r.steps {
            Some(steps) => steps.into_iter().map(Into::into).collect(),
            None if r.single.key.is_some() => vec![r.single.into()],
            None => Vec::new(),
        };
        SeqConfig {
            name: r.name,
            steps,
            mode: r.mode.unwrap_or_default(),
            independent_key: r.independent_key,
            off: r.off,
        }
    }
}

/// What a sequence does while sending is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SeqMode {
    /// Cycle through the steps, waiting between them.
    #[default]
    Loop,
    /// Keep a single key pressed for as long as sending is on.
    Hold,
}

impl Config {
    /// Reads and decodes a config file. Every problem — a missing file,
    /// permissions, bytes that are not UTF-8, TOML that does not parse — comes
    /// back as `Err` with a message naming the file; the program stays up and
    /// the interface falls back to an empty config. The `String` in `Ok` is
    /// the version marker the file was written with (empty = none).
    pub fn load(path: &Path) -> Result<(Self, String), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw: RawConfig = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        let version = raw.version.clone();
        Ok((Config::from(raw), version))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        // Write next to the target and rename, so a crash never leaves half a config.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml()).map_err(err)?;
        std::fs::rename(&tmp, path).map_err(err)
    }

    pub fn to_toml(&self) -> String {
        let q = |s: &str| toml::Value::String(s.to_string()).to_string();
        let mut out = String::from("# keysender config (written by the keysender GUI)\n\n");
        // The format marker: a file from another version says so, and the
        // interface warns instead of guessing.
        out += &format!("version = {}\n", q(CONFIG_VERSION));
        out += &format!("hotkey = {}\n", q(&self.hotkey));
        out += &format!("window = {}\n", q(&self.window));
        out += &format!("require_focus = {}\n", self.require_focus);
        out += &format!("hold = {}\n", num(self.hold));
        out += &format!("quick_pause = {}\n", num(self.quick_pause));
        out += &format!("double_click = {}\n", num(self.double_click));
        out += &format!("language = {}\n", q(&self.language));
        out += &format!("theme_color = {}\n", q(&self.theme_color));
        out += &format!("window_width = {}\n", num(self.window_width));
        out += &format!("window_height = {}\n", num(self.window_height));
        out += &format!("active = {}\n", self.active);
        // Python-keysender compatibility: the top-level [[keys]] mirrors the
        // active configuration, so a Python keysender reads exactly what the
        // GUI sends.
        if let Some(profile) = self.configs.get(self.active) {
            for seq in &profile.sequences {
                out += &seq_toml("keys", seq);
            }
        }
        for profile in &self.configs {
            out += &format!("\n[[configs]]\nname = {}\n", q(&profile.name));
            for seq in &profile.sequences {
                out += &seq_toml("configs.keys", seq);
            }
        }
        out
    }

    /// Whether two configs differ in everything the engine and the hotkey
    /// binding care about. The sequences' on/off switches are runtime state
    /// the form mirrors back from the engine, not edits, so a flip between
    /// two saves must not count as a change: restarting the sequences on
    /// every switch would reset their steps and, in pathological setups,
    /// feed back into itself.
    pub fn same_modulo_off(&self, other: &Config) -> bool {
        let mut a = self.clone();
        let mut b = other.clone();
        for cf in a.configs.iter_mut().chain(b.configs.iter_mut()) {
            for seq in &mut cf.sequences {
                seq.off = false;
            }
        }
        a == b
    }

    /// Check everything and resolve key names to evdev codes.
    pub fn compile(&self) -> Result<Profile, String> {
        let triggers = keys::parse_triggers(&self.hotkey).map_err(|e| format!("hotkey: {e}"))?;
        // The global hotkey's keyboard triggers, as parsed combos: an
        // independent hotkey may not repeat any of them.
        let global_combos: Vec<Combo> = triggers.keyboard.iter().filter_map(|c| keys::parse_combo(c).ok()).collect();
        positive("hold", self.hold)?;
        positive("quick pause", self.quick_pause)?;
        positive("double click", self.double_click)?;

        // Only the active configuration is sent; the others just wait.
        let source = match self.configs.get(self.active).or_else(|| self.configs.first()) {
            Some(profile) => &profile.sequences,
            None => return Err("the config has no configurations".into()),
        };
        let mut sequences = Vec::new();
        let mut hold_steps = Vec::new();
        for (pos, seq) in source.iter().enumerate() {
            let name = seq.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("seq{}", pos + 1));
            // The sequence's own hotkey, when given: a keyboard combination
            // that never repeats the global one.
            let own_key = seq.independent_key.trim();
            if !own_key.is_empty() {
                let combo = keys::parse_own_key(own_key).map_err(|e| format!("sequence {name:?}: independent hotkey: {e}"))?;
                if global_combos.contains(&combo) {
                    return Err(format!(
                        "sequence {name:?}: independent hotkey {own_key:?} conflicts with the main hotkey"
                    ));
                }
            }
            if seq.steps.is_empty() {
                return Err(format!("sequence {name:?} has no steps"));
            }
            if seq.mode == SeqMode::Hold {
                // One key, kept pressed for as long as the sequence is on;
                // the wait, hold and random-delay fields do not exist here.
                let key = seq.steps[0].key.trim();
                let combo = keys::hold_combo(key).map_err(|e| format!("sequence {name:?}: {e}"))?;
                hold_steps
                    .push(HoldSeq { pos, off: seq.off, step: Step { label: key.to_string(), combo, wait: 0.0, hold: 0.0, random_delay: 0.0 } });
                continue;
            }
            let mut steps = Vec::new();
            for st in &seq.steps {
                let combo = keys::parse_combo(&st.key).map_err(|e| format!("sequence {name:?}: {e}"))?;
                positive(&format!("sequence {name:?}: wait of step {:?}", st.key), st.wait)?;
                let hold = st.hold.unwrap_or(self.hold);
                positive(&format!("sequence {name:?}: hold of step {:?}", st.key), hold)?;
                positive(&format!("sequence {name:?}: random delay of step {:?}", st.key), st.random_delay)?;
                steps.push(Step { label: st.key.clone(), combo, wait: st.wait, hold, random_delay: st.random_delay });
            }
            // A loop that never waits would spin flat out and flood the game.
            if steps.iter().map(|s| s.wait).sum::<f64>() <= 0.0 {
                return Err(format!("sequence {name:?} must wait a total of more than 0 seconds per loop"));
            }
            sequences.push(Sequence { name, steps, pos, off: seq.off });
        }

        Ok(Profile {
            window: self.window.trim().to_lowercase(),
            require_focus: self.require_focus,
            sequences,
            hold_steps,
            quick_pause: self.quick_pause,
            double_click: self.double_click,
            toggle_codes: triggers.mouse,
        })
    }
}

fn positive(what: &str, v: f64) -> Result<(), String> {
    if v.is_finite() && v >= 0.0 { Ok(()) } else { Err(format!("{what} must be 0 or more seconds")) }
}

/// One `[[keys]]` / `[[configs.keys]]` block, with its steps.
fn seq_toml(header: &str, seq: &SeqConfig) -> String {
    let q = |s: &str| toml::Value::String(s.to_string()).to_string();
    let mut out = format!("\n[[{header}]]\n");
    if let Some(name) = &seq.name {
        out += &format!("name = {}\n", q(name));
    }
    if seq.mode == SeqMode::Hold {
        out += "mode = \"hold\"\n";
    }
    if !seq.independent_key.is_empty() {
        out += &format!("independent_key = {}\n", q(&seq.independent_key));
    }
    if seq.off {
        out += "off = true\n";
    }
    out += "steps = [\n";
    for st in &seq.steps {
        out += &format!("  {{ key = {}, wait = {}", q(&st.key), num(st.wait));
        if let Some(h) = st.hold {
            out += &format!(", hold = {}", num(h));
        }
        if st.random_delay > 0.0 {
            out += &format!(", random_delay = {}", num(st.random_delay));
        }
        out += " },\n";
    }
    out += "]\n";
    out
}

/// A float the way TOML wants it (`1.0`, not `1`).
fn num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.1}") } else { format!("{v}") }
}

/// One action in a sequence: a key or mouse button, then a wait.
#[derive(Debug, Clone)]
pub struct Step {
    pub label: String,
    pub combo: Combo,
    pub wait: f64,
    pub hold: f64,
    /// Upper bound of the fresh random delay drawn before the step fires;
    /// 0 = off. See [`StepConfig::random_delay`].
    pub random_delay: f64,
}

/// A looping sequence, with where it sits in the configuration (the index
/// its on/off switch is kept under) and whether that switch is off.
#[derive(Debug, Clone)]
pub struct Sequence {
    pub name: String,
    pub steps: Vec<Step>,
    pub pos: usize,
    pub off: bool,
}

/// A hold-mode sequence: the one step it keeps pressed, plus its position
/// and whether its on/off switch is off.
#[derive(Debug, Clone)]
pub struct HoldSeq {
    pub pos: usize,
    pub off: bool,
    pub step: Step,
}

/// A validated config, ready for the engine.
#[derive(Debug, Clone, Default)]
pub struct Profile {
    /// Lower-cased; "" matches nothing in particular.
    pub window: String,
    pub require_focus: bool,
    pub sequences: Vec<Sequence>,
    pub hold_steps: Vec<HoldSeq>,
    pub quick_pause: f64,
    pub double_click: f64,
    pub toggle_codes: Vec<KeyCode>,
}

impl Profile {
    /// Whether sending is restricted to the target window.
    pub fn needs_focus(&self) -> bool {
        self.require_focus && !self.window.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PYTHON_CONFIG: &str = r#"
hotkey = "F9"
window = "Diablo IV"
require_focus = true
hold = 0.05
mouse_hotkey = "F3"
quick_pause = 2.0
double_click = 0.3
hold_keys = "rmb"

[[keys]]
key = "1"
interval = 0.31

[[keys]]
name = "skills"
steps = [
  { key = "2", wait = 0.3 },
  { key = "shift+3", wait = 1, hold = 0.1 },
]
"#;

    #[test]
    fn reads_the_python_format() {
        let cfg: Config = toml::from_str(PYTHON_CONFIG).unwrap();
        // No [[configs]] in the file: the top-level [[keys]] becomes one
        // nameless profile.
        assert_eq!(cfg.configs.len(), 1);
        assert_eq!(cfg.configs[0].name, "");
        assert_eq!(cfg.configs[0].sequences.len(), 2);
        assert_eq!(
            cfg.configs[0].sequences[0].steps,
            vec![StepConfig { key: "1".into(), wait: 0.31, hold: None, random_delay: 0.0 }]
        );
        assert_eq!(cfg.configs[0].sequences[1].name.as_deref(), Some("skills"));
        assert_eq!(
            cfg.configs[0].sequences[1].steps[1],
            StepConfig { key: "shift+3".into(), wait: 1.0, hold: Some(0.1), random_delay: 0.0 }
        );

        let p = cfg.compile().unwrap();
        assert_eq!(p.window, "diablo iv");
        assert_eq!(p.sequences[0].name, "seq1");
        assert_eq!(p.sequences[0].steps[0].hold, 0.05);
        assert_eq!(p.sequences[1].steps[1].hold, 0.1);
        assert!(p.hold_steps.is_empty());
        // The file's `mouse_hotkey` / `hold_keys` are gone from the format;
        // an old file still loads, its leftover fields ignored.
        assert!(p.toggle_codes.is_empty());
    }

    #[test]
    fn reads_unified_hotkeys_and_hold_sequences() {
        let cfg: Config = toml::from_str(
            r#"
            hotkey = "F3|F9|Mouse4"
            [[configs]]
            name = "mixed"
            [[configs.keys]]
            name = "held"
            mode = "hold"
            steps = [{ key = "rmb" }]
            [[configs.keys]]
            steps = [{ key = "1", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert_eq!(cfg.configs[0].sequences[0].mode, SeqMode::Hold);
        assert_eq!(cfg.configs[0].sequences[1].mode, SeqMode::Loop);
        let p = cfg.compile().unwrap();
        // Mouse triggers go to the watcher, keyboard ones to KWin.
        assert_eq!(p.toggle_codes, crate::platform::mouse_trigger_codes("mouse4"));
        assert_eq!(p.hold_steps.len(), 1);
        assert_eq!(p.hold_steps[0].step.label, "rmb");
        assert!(!p.hold_steps[0].off);
        assert_eq!(p.sequences.len(), 1);
        assert_eq!(p.sequences[0].steps[0].label, "1");
        // The saved file keeps the mode, and comes back unchanged.
        let again: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(cfg, again);
        assert!(cfg.to_toml().contains("mode = \"hold\""));
    }

    #[test]
    fn reads_named_configs_and_sends_the_active_one() {
        let cfg: Config = toml::from_str(
            r#"
            active = 1
            [[configs]]
            name = "first"
            [[configs.keys]]
            steps = [{ key = "1", wait = 0.3 }]

            [[configs]]
            name = "second"
            [[configs.keys]]
            steps = [{ key = "2", wait = 0.4 }]
            "#,
        )
        .unwrap();
        assert_eq!(cfg.configs.len(), 2);
        assert_eq!(cfg.configs[0].name, "first");
        assert_eq!(cfg.configs[1].name, "second");
        assert_eq!(cfg.active, 1);
        // Only the active configuration's sequences are compiled.
        let p = cfg.compile().unwrap();
        assert_eq!(p.sequences.len(), 1);
        assert_eq!(p.sequences[0].steps[0].label, "2");

        // What is saved comes back unchanged, mirror and all.
        let again: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(cfg, again);
        // The top-level [[keys]] mirrors the active configuration, so a
        // Python keysender reads what the GUI sends.
        assert!(cfg.to_toml().contains("[[keys]]"));

        // An out-of-range active index clamps to the last configuration.
        let clamped: Config = toml::from_str(
            r#"
            active = 9
            [[configs]]
            name = "only"
            [[configs.keys]]
            steps = [{ key = "1", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert_eq!(clamped.active, 0);
    }

    #[test]
    fn reads_random_delay_and_window_size() {
        let cfg: Config = toml::from_str(
            r#"
            window_width = 1024.5
            window_height = 768.0
            [[keys]]
            steps = [{ key = "1", wait = 0.3, random_delay = 0.1 }]
            "#,
        )
        .unwrap();
        assert_eq!(cfg.window_width, 1024.5);
        assert_eq!(cfg.window_height, 768.0);
        assert_eq!(cfg.configs[0].sequences[0].steps[0].random_delay, 0.1);
        assert_eq!(cfg.compile().unwrap().sequences[0].steps[0].random_delay, 0.1);
        // What is saved comes back unchanged.
        let again: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(cfg, again);
    }

    #[test]
    fn save_format_round_trips() {
        let mut cfg: Config = toml::from_str(PYTHON_CONFIG).unwrap();
        cfg.window = "quote \" and \\ slash".into();
        let again: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(cfg, again);
        assert_eq!(Config::default(), toml::from_str(&Config::default().to_toml()).unwrap());
    }

    #[test]
    fn empty_file_is_the_default() {
        let cfg: Config = toml::from_str("").unwrap();
        assert_eq!(cfg, Config::default());
        assert!(cfg.compile().is_ok());
    }

    #[test]
    fn version_marker_and_broken_files() {
        // Saved files carry the current marker and come back with it.
        let cfg = Config::default();
        let toml = cfg.to_toml();
        assert!(toml.contains(&format!("version = \"{}\"\n", CONFIG_VERSION)));
        let dir = std::env::temp_dir().join(format!("keysender-version-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("config.toml");
        std::fs::write(&file, &toml).unwrap();
        let (back, version) = Config::load(&file).unwrap();
        assert_eq!(version, CONFIG_VERSION);
        assert_eq!(back, cfg);

        // A file without a marker is legacy: it loads, empty marker.
        std::fs::write(&file, "hotkey = \"F9\"\n").unwrap();
        let (back, version) = Config::load(&file).unwrap();
        assert_eq!(version, "");
        assert_eq!(back.hotkey, "F9");

        // A marker from a different version is reported as written.
        std::fs::write(&file, "version = \"9.9.9\"\n").unwrap();
        let (_, version) = Config::load(&file).unwrap();
        assert_eq!(version, "9.9.9");

        // Broken files are errors with a message, never panics.
        assert!(Config::load(&dir.join("missing.toml")).is_err());
        std::fs::write(&file, "hotkey = [unclosed").unwrap();
        assert!(Config::load(&file).is_err());
        std::fs::write(&file, [0xFFu8, 0xFE, 0xFD]).unwrap(); // not UTF-8
        assert!(Config::load(&file).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_and_writes_under_chinese_paths() {
        // Config files live wherever the user keeps them — Chinese directory
        // and file names included. Everything on this path (save, load, the
        // temp file next to it) goes through the OS as UTF-8.
        let dir = std::env::temp_dir().join(format!("老沙配置-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("按键宏.toml");
        let cfg = Config::default();
        cfg.save(&file).unwrap();
        let (back, version) = Config::load(&file).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(version, CONFIG_VERSION);
        // A legacy file (no marker) under a Chinese name loads as well.
        std::fs::write(&file, "hotkey = \"F3\"\n").unwrap();
        let (back, version) = Config::load(&file).unwrap();
        assert_eq!(back.hotkey, "F3");
        assert_eq!(version, "");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn reads_independent_hotkeys_and_checks_them() {
        let cfg: Config = toml::from_str(
            r#"
            hotkey = "F9|Mouse4"
            [[configs]]
            name = "mixed"
            [[configs.keys]]
            name = "own"
            independent_key = "F5"
            off = true
            steps = [{ key = "1", wait = 0.3 }]
            [[configs.keys]]
            name = "plain"
            steps = [{ key = "2", wait = 0.3 }]
            "#,
        )
        .unwrap();
        let p = cfg.compile().unwrap();
        assert_eq!(p.sequences[0].pos, 0);
        // The off switch is carried through, and so is the key.
        assert!(p.sequences[0].off);
        assert!(!p.sequences[1].off);

        // What is saved comes back unchanged, off state included.
        let again: Config = toml::from_str(&cfg.to_toml()).unwrap();
        assert_eq!(cfg, again);
        assert!(cfg.to_toml().contains("off = true"));
        assert!(cfg.to_toml().contains("independent_key"));

        // Two sequences may share one independent key...
        let shared: Config = toml::from_str(
            r#"
            hotkey = "F9"
            [[configs]]
            [[configs.keys]]
            independent_key = "F5"
            steps = [{ key = "1", wait = 0.3 }]
            [[configs.keys]]
            independent_key = "f5"
            steps = [{ key = "2", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert!(shared.compile().is_ok());

        // ...but not the global one, and not a mouse trigger. An empty key
        // means no secondary switch at all, which is fine.
        let bad = |cfg: &Config| cfg.compile().unwrap_err();
        let clash: Config = toml::from_str(
            r#"
            hotkey = "F9|ctrl+F5"
            [[configs]]
            [[configs.keys]]
            independent_key = "ctrl+f5"
            steps = [{ key = "1", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert!(bad(&clash).contains("conflicts"));
        let mouse: Config = toml::from_str(
            r#"
            hotkey = "F9"
            [[configs]]
            [[configs.keys]]
            independent_key = "mouse4"
            steps = [{ key = "1", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert!(bad(&mouse).contains("keyboard"));
        let plain: Config = toml::from_str(
            r#"
            hotkey = "F9"
            [[configs]]
            [[configs.keys]]
            independent_key = ""
            steps = [{ key = "1", wait = 0.3 }]
            "#,
        )
        .unwrap();
        assert!(plain.compile().is_ok());
    }

    #[test]
    fn rejects_bad_configs() {
        let bad = |edit: fn(&mut Config)| {
            let mut cfg: Config = toml::from_str(PYTHON_CONFIG).unwrap();
            edit(&mut cfg);
            cfg.compile().unwrap_err()
        };
        assert!(bad(|c| c.hotkey = "ctrl+lmb".into()).contains("hotkey"));
        assert!(bad(|c| c.hotkey = "F9|zzz".into()).contains("hotkey"));
        assert!(bad(|c| c.hotkey = "F9|".into()).contains("hotkey"));
        assert!(bad(|c| c.configs[0].sequences[0].steps[0].wait = 0.0).contains("more than 0"));
        assert!(bad(|c| c.configs[0].sequences[0].steps[0].wait = -1.0).contains("0 or more"));
        assert!(bad(|c| c.configs[0].sequences[1].steps[0].random_delay = -1.0).contains("random delay"));
        assert!(bad(|c| c.configs[0].sequences[1].steps.clear()).contains("no steps"));
        assert!(bad(|c| c.configs[0].sequences[1].steps[0].key = "".into()).contains("empty"));
        // A hold sequence accepts only mouse buttons and 1-9 / a-z.
        assert!(bad(|c| {
            c.configs[0].sequences[0].mode = SeqMode::Hold;
            c.configs[0].sequences[0].steps[0].key = "F5".into();
        })
        .contains("hold key"));
        assert!(bad(|c| {
            c.configs[0].sequences[0].mode = SeqMode::Hold;
            c.configs[0].sequences[0].steps[0].key = "ctrl+1".into();
        })
        .contains("hold key"));
    }
}
