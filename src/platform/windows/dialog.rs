//! Picking a file: the system's own open-file dialog (`GetOpenFileNameW`),
//! blocking by design — call it from a worker thread, never from the
//! interface thread. The old-style dialog needs no COM, so it works from any
//! thread the interface chooses to ask on.

use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
use windows::core::PCWSTR;
use windows::core::PWSTR;

/// Asks the desktop which file the user wants: `title` heads the window,
/// `dir` is where it opens (the directory of the current config, when there
/// is one). `None` means the dialog was cancelled or nothing could open one.
pub fn pick_file(title: &str, dir: Option<&Path>) -> Option<PathBuf> {
    unsafe {
        // The picked path lands here, NUL-terminated; 64k characters cover
        // any path Windows accepts.
        let mut buf = vec![0u16; 64 * 1024];
        let title_w = wide(title);
        let dir_w = dir
            .filter(|d| d.is_dir())
            .map(|d| d.as_os_str().encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>());
        // Description / pattern pairs, each NUL-terminated, list NUL-terminated.
        let filter_w = wide("TOML (*.toml)\0*.toml\0All files (*.*)\0*.*\0\0");

        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = GetDesktopWindow();
        ofn.lpstrFilter = PCWSTR(filter_w.as_ptr());
        ofn.lpstrFile = PWSTR(buf.as_mut_ptr());
        ofn.nMaxFile = buf.len() as u32;
        ofn.lpstrInitialDir = dir_w.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr()));
        ofn.lpstrTitle = PCWSTR(title_w.as_ptr());
        ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

        if !GetOpenFileNameW(&mut ofn).as_bool() {
            // Cancelled, or the dialog could not open; either way, nothing.
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..end])))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
