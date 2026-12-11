//! keysender: repeatedly send keystrokes / mouse clicks to a game window,
//! toggled by a hotkey.
//!
//!   - input is injected through the platform module (a virtual keyboard/mouse
//!     on /dev/uinput on Linux, SendInput on Windows)
//!   - the platform registers the global toggle hotkey and reports which
//!     window is focused (a KWin script over D-Bus on Linux)
//!   - the window (GPUI) shows the state and edits the config

mod config;
mod engine;
mod keys;
mod lang;
mod platform;
mod rng;
mod ui;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, Once};
use gpui_kit::TaskExt;

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, AppContext, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

use config::Config;
use engine::Engine;
use lang::Lang;

/// Where per-user state lives: ~/.config/keysender on Linux,
/// %APPDATA%\keysender on Windows (the home directory as the fallback).
fn config_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default();
    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_default();
    base.join("keysender")
}

/// The config file name: the program's own, everywhere.
const CONFIG_FILE: &str = "oskeyhelper.toml";

fn config_path() -> PathBuf {
    if let Some(arg) = std::env::args_os().nth(1) {
        return PathBuf::from(arg);
    }
    let local = PathBuf::from(CONFIG_FILE);
    if local.exists() {
        return local;
    }
    let saved = config_dir().join(CONFIG_FILE);
    if saved.exists() {
        return saved;
    }
    // Nothing to load anywhere: start from an empty config and write the
    // file where the program was started from when it exits.
    local
}

/// Where the light/dark choice is remembered, apart from the game config.
pub fn theme_path() -> PathBuf {
    config_dir().join("theme")
}

fn main() {
    let path = config_path();
    let engine = Engine::new();

    let desktop = match platform::connect_desktop(engine.clone()) {
        Ok(d) => d,
        Err(err) => {
            eprintln!("keysender: {err}");
            std::process::exit(1);
        }
    };

    // The interface keeps the last config it saw here; exits that never
    // reach the window close (Ctrl+C, a signal) fall back to it below.
    let snapshot = Arc::new(Mutex::new(None::<Config>));

    // Whatever way we go down, take the KWin script and the held keys with us.
    let cleanup = {
        let (engine, desktop, snapshot, path) = (engine.clone(), desktop.clone(), snapshot.clone(), path.clone());
        move || {
            static ONCE: Once = Once::new();
            ONCE.call_once(|| {
                engine.shutdown();
                desktop.stop();
                // A fresh start writes its empty config out on the way down,
                // so the file is there next time even if the window never
                // closed properly. The window-close handler saves the same
                // config with the live window size; this only fills in when
                // that never ran.
                if !path.exists()
                    && let Ok(guard) = snapshot.lock()
                    && let Some(cfg) = &*guard
                    && let Err(err) = cfg.save(&path)
                {
                    eprintln!("keysender: could not save the config: {err}");
                }
            });
        }
    };
    {
        let cleanup = cleanup.clone();
        let _ = ctrlc::set_handler(move || {
            cleanup();
            std::process::exit(0);
        });
    }

    // Problems with the config are shown in the window rather than fatal.
    let (config, load_error, file_version) = if path.exists() {
        match Config::load(&path) {
            Ok((cfg, version)) => (cfg, None, version),
            Err(err) => (Config::default(), Some(err), config::CONFIG_VERSION.to_string()),
        }
    } else {
        engine.log(format!("no config at {} yet; an empty one is written there when the program exits", path.display()));
        (Config::default(), None, config::CONFIG_VERSION.to_string())
    };
    let lang = Lang::load(&config.language);

    let quit_cleanup = cleanup.clone();
    // The window reopens at the size it was left at (clamped to something
    // sane; the platform still enforces the minimum size).
    let (win_w, win_h) = (config.window_width.clamp(200., 20000.), config.window_height.clamp(200., 20000.));
    // Serve the component library's icons (the checkbox tick, chevrons, the
    // globe, …) from the embedded asset catalog. Without an asset source
    // every SVG the library renders — including the checkbox tick — comes
    // out blank.
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets::new(""))
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            // Dark unless the user picked light with the button in the window.
            let light = std::fs::read_to_string(theme_path()).is_ok_and(|t| t.trim() == "light");
            Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
            ui::set_accent(&config.theme_color, cx);
            ui::apply_accent(cx);
            cx.on_window_closed(move |cx, _| {
                quit_cleanup();
                cx.quit();
            })
            .detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(win_w as f32), px(win_h as f32)), cx))),
                // Below this the header cells squeeze the status text away
                // and the form fields lose their width; nothing breaks, but
                // nothing reads well either.
                window_min_size: Some(size(px(720.), px(520.))),
                // The title comes from the language file and is kept in sync
                // with language switches by the view (Window::set_window_title).
                titlebar: Some(TitlebarOptions {
                    title: Some(lang.window_title().into()),
                    ..Default::default()
                }),
                app_id: Some("keysender".into()),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    ui::KeysenderView::new(
                        engine,
                        desktop,
                        path,
                        config,
                        lang,
                        load_error,
                        file_version,
                        snapshot,
                        window,
                        cx,
                    )
                })
            })
            // The window opens asynchronously now; nothing here needs the
            // handle, so let the task run in the background and log a
            // failure instead of panicking on it.
            .detach_and_log_err(cx);
            cx.activate(true);
        });
    cleanup();
}
