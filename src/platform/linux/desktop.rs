//! Talks to KWin over the session bus: loads a small script that registers the
//! global toggle hotkey and each sequence's independent one, and calls us back
//! on hotkey presses and focus changes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;

use crate::engine::Engine;
use crate::keys::Triggers;
use crate::platform::{Desktop, OwnKey};

use super::qt_sequence;

const BUS_NAME: &str = "local.keysender";
const KWIN_PLUGIN: &str = "keysender";
const SHORTCUT_TEXT: &str = "keysender: toggle sending";

const KWIN: (&str, &str, &str) = ("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting");
const ACCEL: (&str, &str, &str) = ("org.kde.kglobalaccel", "/kglobalaccel", "org.kde.KGlobalAccel");

/// The object KWin's script calls back into.
struct Callbacks {
    engine: Arc<Engine>,
}

#[zbus::interface(name = "local.keysender")]
impl Callbacks {
    fn toggle(&self) {
        self.engine.toggle();
    }

    /// An independent sequence hotkey fired: `pos` is its position in the
    /// active configuration, as the string the KWin script sends.
    fn own(&self, pos: String) {
        match pos.parse::<usize>() {
            Ok(pos) => self.engine.toggle_own(pos),
            Err(_) => self.engine.log(format!("KWin sent an unreadable sequence position: {pos:?}")),
        }
    }

    fn active(&self, caption: String, class: String, name: String) {
        self.engine.window_activated(&caption, &class, &name);
    }
}

struct KwinDesktop {
    conn: Connection,
    /// The script file while it is loaded into KWin.
    script: Mutex<Option<PathBuf>>,
    /// Every shortcut the loaded script registered, as `(name, Qt sequence)`,
    /// so `unload` can clear exactly those bindings.
    bindings: Mutex<Vec<(String, String)>>,
}

/// A JS string literal.
fn js(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii_graphic() || c == ' ' => out.push(c),
            c => c.encode_utf16(&mut [0; 2]).iter().for_each(|u| out += &format!("\\u{u:04x}")),
        }
    }
    out + "\""
}

/// The KWin helper script: reports window focus, and registers one shortcut
/// per entry. An entry is `(name, Qt sequence, position of the sequence whose
/// independent hotkey it is)`; an independent entry's callback reports the
/// sequence to us, a global one toggles the switch.
fn kwin_script(entries: &[(String, String, Option<usize>)]) -> String {
    let items: Vec<String> = entries
        .iter()
        .map(|(name, seq, own)| {
            format!("{{name: {}, seq: {}, own: {}, pos: {}}}", js(name), js(seq), own.is_some(), own.unwrap_or(0))
        })
        .collect();
    format!(
        r#"const SVC = {svc}, IFACE = {svc};
function report(w) {{
    callDBus(SVC, "/", IFACE, "Active",
             w ? String(w.caption) : "", w ? String(w.resourceClass) : "", w ? String(w.resourceName) : "");
}}
workspace.windowActivated.connect(report);
report(workspace.activeWindow);
[{items}].forEach(function (e) {{
    registerShortcut(e.name, {text}, e.seq, function () {{
        if (e.own) {{
            // The position travels as a string: KWin converts a JS number to
            // a D-Bus numeric variant we cannot reliably match, while a
            // string always arrives as the string the interface expects.
            callDBus(SVC, "/", IFACE, "Own", String(e.pos));
        }} else {{
            callDBus(SVC, "/", IFACE, "Toggle");
        }}
    }});
}});
"#,
        svc = js(BUS_NAME),
        items = items.join(","),
        text = js(SHORTCUT_TEXT),
    )
}

impl KwinDesktop {
    /// Claims the bus name (so only one keysender runs at a time) and exposes
    /// the callbacks. The hotkeys are registered separately by
    /// [`Desktop::set_hotkey`].
    fn connect(engine: Arc<Engine>) -> Result<Self, String> {
        let conn = Builder::session()
            .and_then(|b| b.name(BUS_NAME))
            .and_then(|b| b.serve_at("/", Callbacks { engine }))
            .and_then(|b| b.build())
            .map_err(|err| match err {
                zbus::Error::NameTaken => "another keysender is already running".to_string(),
                err => format!("cannot connect to the session bus: {err}"),
            })?;
        Ok(Self { conn, script: Mutex::new(None), bindings: Mutex::new(Vec::new()) })
    }

    fn unload(&self) {
        // Errors are expected here: usually there is simply nothing to unload.
        let _ = self.conn.call_method(Some(KWIN.0), KWIN.1, Some(KWIN.2), "unloadScript", &(KWIN_PLUGIN,));
        // Drop the saved bindings so a changed hotkey takes effect.
        let bindings = std::mem::take(&mut *self.bindings.lock().unwrap_or_else(|e| e.into_inner()));
        for (name, _) in &bindings {
            let _ = self.conn.call_method(Some(ACCEL.0), ACCEL.1, Some(ACCEL.2), "unregister", &("kwin", name.as_str()));
        }
        if let Some(path) = self.script.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Desktop for KwinDesktop {
    /// (Re)load the KWin script with the Qt sequences of the global hotkey's
    /// keyboard triggers and of every independent sequence hotkey. Returns a
    /// warning if KWin did not bind any of them.
    fn set_hotkey(&self, triggers: &Triggers, own: &[OwnKey]) -> Result<Option<String>, String> {
        let mut entries: Vec<(String, String, Option<usize>)> = Vec::new();
        for (i, combo) in triggers.keyboard.iter().enumerate() {
            entries.push((format!("keysender-toggle-{i}"), qt_sequence(combo)?, None));
        }
        for key in own {
            entries.push((format!("keysender-own-{}", key.pos), qt_sequence(&key.combo)?, Some(key.pos)));
        }
        self.unload(); // also clears a script left over from a crash

        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let path = dir.join(format!("keysender-{}.js", std::process::id()));
        std::fs::write(&path, kwin_script(&entries)).map_err(|e| format!("{}: {e}", path.display()))?;
        *self.script.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
        *self.bindings.lock().unwrap_or_else(|e| e.into_inner()) =
            entries.iter().map(|(name, seq, _)| (name.clone(), seq.clone())).collect();

        let load = || -> zbus::Result<()> {
            let reply =
                self.conn.call_method(Some(KWIN.0), KWIN.1, Some(KWIN.2), "loadScript", &(path.to_string_lossy(), KWIN_PLUGIN))?;
            let id: i32 = reply.body().deserialize()?;
            let script = format!("/Scripting/Script{id}");
            self.conn.call_method(Some(KWIN.0), script.as_str(), Some("org.kde.kwin.Script"), "run", &())?;
            Ok(())
        };
        load().map_err(|err| format!("could not load the KWin helper script (is this KDE Plasma 6 on Wayland?): {err}"))?;

        // Ask what each shortcut ended up bound to; nothing means it was refused.
        let mut unbound = Vec::new();
        for (name, seq, _) in &entries {
            let bound = self
                .conn
                .call_method(
                    Some(ACCEL.0),
                    ACCEL.1,
                    Some(ACCEL.2),
                    "shortcutKeys",
                    &(vec!["kwin", name.as_str(), "KWin", SHORTCUT_TEXT],),
                )
                .ok()
                .and_then(|reply| reply.body().deserialize::<Vec<(Vec<i32>,)>>().ok())
                .is_some_and(|keys| keys.iter().any(|(keys,)| keys.iter().any(|&k| k != 0)));
            if !bound {
                unbound.push(seq.clone());
            }
        }
        Ok((!unbound.is_empty()).then(|| {
            format!(
                "WARNING: hotkey {unbound:?} was not bound; it is probably taken by another global shortcut. \
                 Pick a different hotkey (see System Settings > Shortcuts)."
            )
        }))
    }

    /// Unload the KWin script and forget the shortcuts. Safe to call twice.
    fn stop(&self) {
        self.unload();
    }
}

/// Connect to KWin and hand the engine its hotkey/focus callbacks.
pub fn connect_desktop(engine: Arc<Engine>) -> Result<Arc<dyn Desktop>, String> {
    Ok(Arc::new(KwinDesktop::connect(engine)?))
}
