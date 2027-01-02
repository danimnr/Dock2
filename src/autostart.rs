//! "Iniciar con Windows": a value under the current user's Run key, nothing system-wide, nothing
//! that needs admin. Removing it undoes everything.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("Dock2");

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --keep-taskbar", exe.to_str()?))
}

/// Whether Dock2 is set to start with Windows, reading the value actually stored.
pub fn enabled() -> bool {
    unsafe {
        let mut key = Default::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_QUERY_VALUE, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let mut len = 0u32;
        let found = RegQueryValueExW(key, NAME, None, None, None, Some(&mut len)) == ERROR_SUCCESS;
        _ = RegCloseKey(key);
        found
    }
}

/// Turns autostart on or off; true on success.
pub fn set(on: bool) -> bool {
    unsafe {
        let mut key = Default::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, KEY, None, KEY_SET_VALUE, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let ok = if on {
            let Some(command) = command() else { return false };
            let mut wide: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_mut_ptr() as *const u8, wide.len() * 2);
            RegSetValueExW(key, NAME, None, REG_SZ, Some(bytes)) == ERROR_SUCCESS
        } else {
            RegDeleteValueW(key, NAME) == ERROR_SUCCESS
        };
        _ = RegCloseKey(key);
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_the_exe_path() {
        let cmd = command().expect("current_exe should resolve in the test harness");
        assert!(cmd.starts_with('"'));
        assert!(cmd.ends_with("--keep-taskbar"));
    }
}
