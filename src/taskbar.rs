//! Takes the Windows taskbar out of sight and, above all, gives it back.
//!
//! What the taskbar was like before is written to disk first, so that the guard process, the next start or
//! `Dock2.exe --restore` can put it back however Dock2 ended.

use std::path::PathBuf;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage};
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, FindWindowW, IsWindowVisible, SPI_GETANIMATION, SPI_SETANIMATION, SW_HIDE, SW_SHOWNA, ShowWindow,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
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

/// Whether Windows animates windows as they are minimised and restored.
pub fn animates() -> bool {
    let mut info = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: 0 };
    let size = info.cbSize;
    let into = Some(&mut info as *mut _ as _);
    unsafe { _ = SystemParametersInfoW(SPI_GETANIMATION, size, into, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
    info.iMinAnimate != 0
}

/// For this session only: nothing is written to the user's profile.
fn set_animates(on: bool) {
    let mut info = ANIMATIONINFO { cbSize: size_of::<ANIMATIONINFO>() as u32, iMinAnimate: on as i32 };
    let size = info.cbSize;
    let from = Some(&mut info as *mut _ as _);
    unsafe { _ = SystemParametersInfoW(SPI_SETANIMATION, size, from, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) };
}

/// Turns off Windows' own minimise animation, so that only ours is seen. Undone by `restore`.
pub fn silence_animation() {
    let Some(saved) = folder().map(|f| f.join("animation.state")) else { return };
    if !saved.exists() && (!animates() || std::fs::write(&saved, "1").is_err()) {
        return;
    }
    set_animates(false);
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
    if let Some(animation) = folder().map(|f| f.join("animation.state"))
        && animation.exists()
    {
        set_animates(true);
        _ = std::fs::remove_file(animation);
    }
    let Some(saved) = folder().map(|f| f.join("taskbar.state")) else { return };
    let Ok(before) = std::fs::read_to_string(&saved) else { return };
    if let Some(taskbar) = window() {
        unsafe { _ = ShowWindow(taskbar, SW_SHOWNA) };
        set_state(before.trim().parse().unwrap_or(0));
        _ = std::fs::remove_file(saved);
    }
    // no taskbar right now (Explorer is restarting): the file stays for the next try
}
