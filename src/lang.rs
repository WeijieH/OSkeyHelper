//! The UI language. All interface strings live in separate language files
//! (`lang/en.toml`, `lang/zh.toml`), which are embedded into the binary. The
//! config's `language` key picks one; anything that is not Chinese — or a
//! language file that fails to parse — falls back to English.

use serde::Deserialize;

const EN: &str = include_str!("../lang/en.toml");
const ZH: &str = include_str!("../lang/zh.toml");

/// Every string the interface shows, for one language.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Lang {
    // Program name: the window title is "<app_name> - By Oldsand v<version>".
    pub app_name: String,
    // Status bar.
    pub status_off: String,
    pub status_on: String,
    pub status_paused: String,
    pub status_waiting: String,
    pub status_no_input: String,
    pub status_off_detail: String,
    pub status_on_detail: String,
    pub status_paused_detail: String,
    pub status_waiting_detail: String,
    pub status_no_input_detail: String,
    pub hint_toggle: String,

    // Buttons.
    pub btn_start: String,
    pub btn_stop: String,
    pub btn_light_theme: String,
    pub btn_dark_theme: String,
    pub add_step: String,
    pub add_sequence: String,
    pub remove: String,
    pub remove_step: String,

    // Settings. The `*_hint` strings stay short enough for every language;
    // the `tip_*` strings carry the full mechanism in the label's tooltip.
    pub settings: String,
    pub target_window: String,
    pub target_window_hint: String,
    pub tip_target_window: String,
    pub only_when_focused: String,
    pub only_when_focused_hint: String,
    pub tip_only_when_focused: String,
    pub hotkey: String,
    pub hotkey_hint: String,
    pub tip_hotkey: String,
    pub default_hold: String,
    pub default_hold_hint: String,
    pub tip_default_hold: String,
    pub quick_pause: String,
    pub quick_pause_hint: String,
    pub tip_quick_pause: String,
    pub double_click: String,
    pub double_click_hint: String,
    pub tip_double_click: String,

    // Sequences.
    pub sequences: String,
    pub sequence: String,
    /// The sequence's mode picker: "Loop" / "Hold".
    pub mode_loop: String,
    pub mode_hold: String,
    /// The switch beside the sequence's name: start and stop this sequence
    /// with its own hotkey instead of the global one.
    pub own_hotkey: String,
    /// The tooltip on the independent hotkey field.
    pub tip_own_key: String,
    /// The hint under a hold sequence's single key field.
    pub hold_hint: String,
    /// The hold mode dropdown's tooltip: what may be held down.
    pub tip_hold_key: String,
    pub col_key: String,
    pub col_delay: String,
    pub col_wait: String,
    pub col_hold: String,
    pub no_sequences: String,
    /// "At most {n} sequences"; filled in by [`max_sequences`](Self::max_sequences).
    max_sequences: String,
    /// "At most {n} steps per sequence"; filled in by [`max_steps`](Self::max_steps).
    max_steps: String,

    // Configurations (the tabs above the sequences).
    pub configs: String,
    pub add_config: String,
    pub remove_config: String,
    pub last_config: String,
    /// "Config {n}"; filled in by [`config_name`](Self::config_name).
    config_name: String,
    /// "Active config: {name}"; filled in by [`active_config`](Self::active_config).
    active_config: String,

    // The config file in the header.
    /// Window title of the file picker.
    pub pick_config: String,
    /// "Click to pick another config file (now: {path})"; filled in by
    /// [`pick_config_tip`](Self::pick_config_tip).
    pick_config_tip: String,
    /// Version-mark warnings for a config file that does not match.
    version_warning_legacy: String,
    version_warning_mismatch: String,

    // Log module.
    pub log: String,
    pub log_expand: String,
    pub log_collapse: String,
    pub log_follow: String,
    pub log_follow_tooltip: String,

    // Input placeholders.
    pub ph_window: String,
    pub ph_step_key: String,
    pub ph_delay: String,
    pub ph_hold: String,
    pub ph_seq_name: String,
    pub ph_own_key: String,

    // Error templates; the `{name}` placeholders are filled in below.
    err_not_number: String,
    err_negative: String,
    err_bad_key: String,
    err_seq_key: String,
    err_seq_wait: String,
    err_seq_hold: String,
    err_seq_delay: String,
    err_own_key_empty: String,
    err_own_conflict: String,
    err_hotkey_unavailable: String,
    err_save_failed: String,
    err_config_defaults: String,
    err_config_load: String,
}

impl Lang {
    /// The window title: the localized program name, the byline, and the
    /// version the program was built with.
    pub fn window_title(&self) -> String {
        format!("{} - By Oldsand v{}", self.app_name, env!("CARGO_PKG_VERSION"))
    }

    /// The strings for `code`: Chinese for `zh` (and `zh-*` variants),
    /// English for everything else. A broken language file falls back to
    /// English with a note on stderr.
    pub fn load(code: &str) -> Lang {
        let code = code.trim().to_ascii_lowercase();
        if code.starts_with("zh") {
            match toml::from_str(ZH) {
                Ok(lang) => lang,
                Err(err) => {
                    eprintln!("keysender: the {code} language file is unusable, using English: {err}");
                    english()
                }
            }
        } else {
            english()
        }
    }

    /// "Sequence {n}"
    pub fn sequence(&self, n: usize) -> String {
        fill(&self.sequence, &[("n", &n.to_string())])
    }

    /// "At most {n} sequences", with the interface limit filled in.
    pub fn max_sequences(&self) -> String {
        fill(&self.max_sequences, &[("n", &crate::config::MAX_SEQUENCES.to_string())])
    }

    /// "At most {n} steps per sequence", with the interface limit filled in.
    pub fn max_steps(&self) -> String {
        fill(&self.max_steps, &[("n", &crate::config::MAX_STEPS.to_string())])
    }

    /// "Config {n}", the fallback name of the nth configuration tab.
    pub fn config_name(&self, n: usize) -> String {
        fill(&self.config_name, &[("n", &n.to_string())])
    }

    /// "Active config: {name}"
    pub fn active_config(&self, name: &str) -> String {
        fill(&self.active_config, &[("name", name)])
    }

    /// "Click to pick another config file (now: {path})", the header tooltip.
    pub fn pick_config_tip(&self, path: &str) -> String {
        fill(&self.pick_config_tip, &[("path", path)])
    }

    /// The version-mark warning for a file written with `file` as its
    /// marker while the program runs `current`; an empty marker means the
    /// file carries none at all.
    pub fn version_warning(&self, file: &str, current: &str) -> String {
        if file.is_empty() {
            fill(&self.version_warning_legacy, &[("n", current)])
        } else {
            fill(
                &self.version_warning_mismatch,
                &[("file", file), ("app", current)],
            )
        }
    }

    /// "could not read the config file: {detail}"
    pub fn err_config_load(&self, detail: &str) -> String {
        fill(&self.err_config_load, &[("detail", detail)])
    }

    /// "Sends once a window matching {window} is focused."
    pub fn waiting_detail(&self, window: &str) -> String {
        fill(&self.status_waiting_detail, &[("window", window)])
    }

    /// "Toggle with {hotkey}"
    pub fn toggle_hint(&self, hotkey: &str) -> String {
        fill(&self.hint_toggle, &[("hotkey", hotkey)])
    }

    /// "{what}: {text} is not a number"
    pub fn err_not_number(&self, what: &str, text: &str) -> String {
        fill(&self.err_not_number, &[("what", what), ("text", text)])
    }

    /// "{what}: {text} must not be negative"
    pub fn err_negative(&self, what: &str, text: &str) -> String {
        fill(&self.err_negative, &[("what", what), ("text", text)])
    }

    /// "{what} is not a valid key or key combination"
    pub fn err_bad_key(&self, what: &str) -> String {
        fill(&self.err_bad_key, &[("what", what)])
    }

    pub fn err_seq_key(&self, seq: &str, key: &str) -> String {
        fill(&self.err_seq_key, &[("seq", seq), ("key", key)])
    }

    pub fn err_seq_wait(&self, seq: &str, key: &str) -> String {
        fill(&self.err_seq_wait, &[("seq", seq), ("key", key)])
    }

    pub fn err_seq_hold(&self, seq: &str, key: &str) -> String {
        fill(&self.err_seq_hold, &[("seq", seq), ("key", key)])
    }

    pub fn err_seq_delay(&self, seq: &str, key: &str) -> String {
        fill(&self.err_seq_delay, &[("seq", seq), ("key", key)])
    }

    /// "sequence {seq}: the independent hotkey is on but no key is given"
    pub fn err_own_key_empty(&self, seq: &str) -> String {
        fill(&self.err_own_key_empty, &[("seq", seq)])
    }

    /// "independent hotkey {key} repeats the global hotkey"
    pub fn err_own_conflict(&self, key: &str) -> String {
        fill(&self.err_own_conflict, &[("key", key)])
    }

    pub fn err_hotkey_unavailable(&self, err: &str) -> String {
        fill(&self.err_hotkey_unavailable, &[("err", err)])
    }

    pub fn err_save_failed(&self, err: &str) -> String {
        fill(&self.err_save_failed, &[("err", err)])
    }

    pub fn err_config_defaults(&self, err: &str) -> String {
        fill(&self.err_config_defaults, &[("err", err)])
    }
}

/// Replace the `{name}` placeholders of a language-file template.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

fn english() -> Lang {
    // The English file is the reference the tests below keep honest.
    toml::from_str(EN).expect("the embedded English language file must parse")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_files_parse_and_cover_the_same_keys() {
        // Strict parsing on both sides: a key added to one file and forgotten
        // in the other fails here instead of silently at runtime.
        let en: Lang = toml::from_str(EN).unwrap();
        let zh: Lang = toml::from_str(ZH).unwrap();
        assert_eq!(zh.status_off, "停止");
        assert_ne!(en.btn_start, zh.btn_start);
    }

    #[test]
    fn unknown_codes_fall_back_to_english() {
        assert_eq!(Lang::load("en"), Lang::load(""));
        assert_eq!(Lang::load("fr"), Lang::load("en"));
        assert_eq!(Lang::load("ZH-cn"), Lang::load("zh"));
    }

    #[test]
    fn templates_fill_in() {
        let en = Lang::load("en");
        assert_eq!(en.err_not_number("hold", "abc"), "hold: abc is not a number");
        assert_eq!(en.err_negative("wait", "-5"), "wait: -5 must not be negative");
        assert_eq!(en.err_bad_key("Hotkey"), "Hotkey is not a valid key or key combination");
        assert_eq!(en.err_seq_key("seq1", "1"), "sequence seq1: key 1");
        assert_eq!(en.err_seq_wait("seq1", "1"), "sequence seq1: wait of step 1");
        assert_eq!(en.sequence(3), "Sequence 3");
        assert_eq!(en.toggle_hint("F9"), "Toggle with F9");
    }
}
