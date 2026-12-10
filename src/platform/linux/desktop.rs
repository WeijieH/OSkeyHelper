//! Talks to KWin over the session bus: loads a small script that registers the
//! global toggle hotkey and calls us back on hotkey presses and focus changes.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;

use crate::engine::Engine;
use crate::keys::Triggers;
use crate::platform::Desktop;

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

    fn active(&self, caption: String, class: String, name: String) {
        self.engine.window_activated(&caption, &class, &name);
    }
}

struct KwinDesktop {
    conn: Connection,
    /// The script file while it is loaded into KWin.
    script: Mutex<Option<PathBuf>>,
    /// How many shortcuts the loaded script registered, so `unload` can
    /// clear exactly those bindings.
    shortcuts: Mutex<usize>,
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
/// per keyboard trigger (`keysender-toggle-0`, `-1`, …).
fn kwin_script(seqs: &[String]) -> String {
    let seqs: Vec<String> = seqs.iter().map(|s| js(s)).collect();
    format!(
        r#"const SVC = {svc}, IFACE = {svc};
function report(w) {{
    callDBus(SVC, "/", IFACE, "Active",
             w ? String(w.caption) : "", w ? String(w.resourceClass) : "", w ? String(w.resourceName) : "");
}}
workspace.windowActivated.connect(report);
report(workspace.activeWindow);
[{seqs}].forEach(function (seq, i) {{
    registerShortcut("keysender-toggle-" + i, {text}, seq, function () {{
        callDBus(SVC, "/", IFACE, "Toggle");
    }});
}});
"#,
        svc = js(BUS_NAME),
        seqs = seqs.join(","),
        text = js(SHORTCUT_TEXT),
    )
}

impl KwinDesktop {
    /// Claims the bus name (so only one keysender runs at a time) and exposes
    /// the callbacks. The hotkey is registered separately by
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
        Ok(Self { conn, script: Mutex::new(None), shortcuts: Mutex::new(0) })
    }

    fn unload(&self) {
        // Errors are expected here: usually there is simply nothing to unload.
        let _ = self.conn.call_method(Some(KWIN.0), KWIN.1, Some(KWIN.2), "unloadScript", &(KWIN_PLUGIN,));
        // Drop the saved bindings so a changed hotkey takes effect.
        let count = *self.shortcuts.lock().unwrap_or_else(|e| e.into_inner());
        for i in 0..count {
            let name = format!("keysender-toggle-{i}");
            let _ = self.conn.call_method(Some(ACCEL.0), ACCEL.1, Some(ACCEL.2), "unregister", &("kwin", name.as_str()));
        }
        *self.shortcuts.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        if let Some(path) = self.script.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Desktop for KwinDesktop {
    /// (Re)load the KWin script with the Qt sequences of the keyboard hotkey
    /// triggers as the toggle shortcuts. Returns a warning if KWin did not
    /// bind any of them.
    fn set_hotkey(&self, triggers: &Triggers) -> Result<Option<String>, String> {
        let mut seqs = Vec::new();
        for combo in &triggers.keyboard {
            seqs.push(qt_sequence(combo)?);
        }
        self.unload(); // also clears a script left over from a crash

        let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let path = dir.join(format!("keysender-{}.js", std::process::id()));
        std::fs::write(&path, kwin_script(&seqs)).map_err(|e| format!("{}: {e}", path.display()))?;
        *self.script.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
        *self.shortcuts.lock().unwrap_or_else(|e| e.into_inner()) = seqs.len();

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
        for (i, seq) in seqs.iter().enumerate() {
            let name = format!("keysender-toggle-{i}");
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

    /// Unload the KWin script and forget the shortcut. Safe to call twice.
    fn stop(&self) {
        self.unload();
    }
}

/// Connect to KWin and hand the engine its hotkey/focus callbacks.
pub fn connect_desktop(engine: Arc<Engine>) -> Result<Arc<dyn Desktop>, String> {
    Ok(Arc::new(KwinDesktop::connect(engine)?))
}