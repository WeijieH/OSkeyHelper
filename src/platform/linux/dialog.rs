//! Picking a file: the desktop's own dialog, spawned as a subprocess and
//! waited for. KDE ships `kdialog`, GTK ships `zenity`; whichever exists first
//! answers, so the picker looks native on either desktop. Blocking by design —
//! call it from a worker thread, never from the interface thread.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Asks the desktop which file the user wants: `title` heads the window,
/// `dir` is where it opens (the directory of the current config, when there is
/// one). `None` means the dialog was cancelled or nothing could open one.
pub fn pick_file(title: &str, dir: Option<&Path>) -> Option<PathBuf> {
    for (bin, args) in candidates(title, dir) {
        match Command::new(bin).args(&args).output() {
            // Not installed: try the next desktop's tool.
            Err(_) => continue,
            Ok(out) => {
                let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if out.status.success() && !picked.is_empty() {
                    return Some(PathBuf::from(picked));
                }
                // The dialog ran and the user walked away from it.
                return None;
            }
        }
    }
    None
}

/// One dialog tool with its arguments: KDE's first, GTK's as the fallback.
fn candidates(title: &str, dir: Option<&Path>) -> Vec<(&'static str, Vec<String>)> {
    let start = dir
        .filter(|d| d.is_dir())
        .map_or_else(|| ".".to_string(), |d| format!("{}/", d.display()));
    vec![
        (
            "kdialog",
            vec![
                "--title".into(),
                title.to_string(),
                "--getopenfilename".into(),
                start.clone(),
                "TOML (*.toml)".into(),
            ],
        ),
        (
            "zenity",
            vec![
                format!("--title={title}"),
                "--file-filter=TOML | *.toml".into(),
                format!("--filename={start}"),
            ],
        ),
    ]
}