//! Takes the Windows taskbar out of sight and, above all, gives it back.
//!
//! What the taskbar was like before is written to disk first, so that the guard process, the next start or
//! `Dock2.exe --restore` can put it back however Dock2 ended.

use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible, SW_HIDE, SW_SHOWNA, ShowWindow};
use windows::core::{PCWSTR, w};

/// The folder for everything Dock2 keeps.
pub fn folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("APPDATA")?).join("Dock2");
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

/// The taskbar of the main screen. Other screens keep theirs (auto-hidden) until Dock2 covers them.
fn window() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok() }
}

fn data() -> APPBARDATA {
    APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: window().unwrap_or_default(), ..Default::default() }
}

fn state() -> u32 {
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data()) as u32 }
}

fn set_state(state: u32) {
    let mut data = data();
    data.lParam = LPARAM(state as isize);
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut data) };
}

/// Hides the taskbar. False, with nothing changed, when the way back could not be written down.
pub fn hide() -> bool {
    let Some(saved) = folder().map(|f| f.join("taskbar.state")) else { return false };
    // a file that is already there holds the true "before": a crash left it behind
    if !saved.exists() && std::fs::write(&saved, state().to_string()).is_err() {
        return false;
    }
    set_state(ABS_AUTOHIDE);
    keep_hidden();
    true
}

/// Windows brings it back on its own now and then, for instance with the Windows key.
pub fn keep_hidden() {
    if let Some(taskbar) = window() {
        unsafe {
            if IsWindowVisible(taskbar).as_bool() {
                _ = ShowWindow(taskbar, SW_HIDE);
            }
        }
    }
}

/// Puts the taskbar back the way it was. Safe to call at any time, any number of times.
pub fn restore() {
    let Some(saved) = folder().map(|f| f.join("taskbar.state")) else { return };
    let Ok(before) = std::fs::read_to_string(&saved) else { return };
    if let Some(taskbar) = window() {
        unsafe { _ = ShowWindow(taskbar, SW_SHOWNA) };
        set_state(before.trim().parse().unwrap_or(0));
        _ = std::fs::remove_file(saved);
    }
    // no taskbar right now (Explorer is restarting): the file stays for the next try
}
