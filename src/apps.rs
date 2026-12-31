//! What belongs in the dock: pinned apps and open windows, and what can be done with them.

use crate::taskbar::folder;
use std::path::Path;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, MAX_PATH, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

/// One open window that deserves a place in the dock.
#[derive(Clone, Debug)]
pub struct Window {
    pub hwnd: isize,
    pub exe: String,
    /// The id Windows groups windows by, when the app declares one.
    pub aumid: String,
    pub title: String,
    process: u32,
}

/// Something the user keeps in the dock.
#[derive(Clone, Debug)]
pub struct Pin {
    /// What is opened: a shortcut, a program, or `shell:AppsFolder\<id>`.
    pub path: String,
    /// The program behind it, to recognise its windows.
    pub exe: String,
    pub aumid: String,
    pub name: String,
}

const STORE: &str = "shell:AppsFolder\\";

impl Pin {
    pub fn read(path: &str) -> Pin {
        let name = Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut pin = Pin { path: path.into(), exe: String::new(), aumid: String::new(), name };
        if let Some(id) = path.strip_prefix(STORE) {
            pin.aumid = id.into();
        } else if path.to_ascii_lowercase().ends_with(".lnk") {
            _ = shortcut(&mut pin);
        } else {
            pin.exe = path.into();
        }
        if pin.exe.to_ascii_lowercase().ends_with("\\explorer.exe") {
            pin.name = "Explorador de archivos".into();
        }
        pin
    }

    pub fn owns(&self, window: &Window) -> bool {
        if !self.aumid.is_empty() && !window.aumid.is_empty() {
            return self.aumid.eq_ignore_ascii_case(&window.aumid);
        }
        !self.exe.is_empty() && self.exe.eq_ignore_ascii_case(&window.exe)
    }
}

/// The target and app id inside a .lnk file.
fn shortcut(pin: &mut Pin) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(pin.path.as_str()), STGM_READ)?;
        let mut target = [0u16; MAX_PATH as usize];
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        pin.exe = expand(&text(&target));
        if let Ok(store) = link.cast::<IPropertyStore>() {
            pin.aumid = app_id(&store);
        }
        Ok(())
    }
}

fn expand(path: &str) -> String {
    let mut out = path.to_string();
    for name in ["ProgramFiles", "ProgramFiles(x86)", "SystemRoot", "windir", "LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
        let mark = format!("%{name}%");
        if let Some(at) = out.to_ascii_lowercase().find(&mark.to_ascii_lowercase())
            && let Ok(value) = std::env::var(name)
        {
            out.replace_range(at..at + mark.len(), &value);
        }
    }
    out
}

fn text(wide: &[u16]) -> String {
    String::from_utf16_lossy(&wide[..wide.iter().position(|&c| c == 0).unwrap_or(wide.len())])
}

fn app_id(store: &IPropertyStore) -> String {
    unsafe {
        let Ok(mut value) = store.GetValue(&PKEY_AppUserModel_ID) else { return String::new() };
        let id = match PropVariantToStringAlloc(&value) {
            Ok(p) => {
                let id = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                id
            }
            Err(_) => String::new(),
        };
        _ = PropVariantClear(&mut value);
        id
    }
}

fn pins_file() -> Option<std::path::PathBuf> {
    Some(folder()?.join("pins.txt"))
}

/// The saved pins. On the first start, those of the Windows taskbar.
pub fn load_pins() -> Vec<Pin> {
    if let Some(saved) = pins_file().and_then(|f| std::fs::read_to_string(f).ok()) {
        return saved.lines().filter(|l| !l.trim().is_empty()).map(|l| Pin::read(l.trim())).collect();
    }
    let mut pins = vec![];
    if let Ok(system) = std::env::var("SystemRoot") {
        pins.push(Pin::read(&format!("{system}\\explorer.exe")));
    }
    if let Ok(data) = std::env::var("APPDATA") {
        let folder = Path::new(&data).join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
        let mut links: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
        links.sort();
        for link in links {
            let link = link.to_string_lossy().into_owned();
            if link.to_ascii_lowercase().ends_with(".lnk") {
                let pin = Pin::read(&link);
                if !pin.exe.to_ascii_lowercase().ends_with("\\explorer.exe") {
                    pins.push(pin);
                }
            }
        }
    }
    save_pins(&pins);
    pins
}

pub fn save_pins(pins: &[Pin]) {
    let Some(file) = pins_file() else { return };
    let text: String = pins.iter().map(|p| format!("{}\n", p.path)).collect();
    let part = file.with_extension("new");
    if std::fs::write(&part, text).is_ok() {
        _ = std::fs::rename(part, file);
    }
}

/// The pin that keeps a running app in the dock.
pub fn pin_of(window: &Window) -> Pin {
    let path = if window.aumid.contains('!') { format!("{STORE}{}", window.aumid) } else { window.exe.clone() };
    let mut pin = Pin::read(&path);
    pin.name = app_name(window);
    pin
}

/// A short name for a window's app.
pub fn app_name(window: &Window) -> String {
    let stem = Path::new(&window.exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // Store apps all run inside one host program, so only their title says what they are
    if stem.is_empty() || stem.eq_ignore_ascii_case("ApplicationFrameHost") { window.title.clone() } else { stem }
}

/// The same rules the taskbar follows: visible top-level windows that are not tools or owned helpers.
fn belongs(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
            return false;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let app = style & WS_EX_APPWINDOW.0 != 0;
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !app && (owned || style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0) {
            return false;
        }
        // windows on other virtual desktops and suspended Store apps are "cloaked"
        let mut cloaked = 0u32;
        _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as _, 4);
        cloaked == 0
    }
}

fn describe(hwnd: HWND) -> Window {
    unsafe {
        let mut title = [0u16; 256];
        GetWindowTextW(hwnd, &mut title);
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process));
        let mut exe = String::new();
        // "limited information" is all that is needed, and works for elevated apps too
        if let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) {
            let (mut path, mut len) = ([0u16; 1024], 1024u32);
            if QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok() {
                exe = text(&path);
            }
            _ = CloseHandle(handle);
        }
        let aumid = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd).map(|s| app_id(&s)).unwrap_or_default();
        Window { hwnd: hwnd.0 as isize, exe, aumid, title: text(&title), process }
    }
}

/// A window seen before only needs looking at again if its handle went to another process, or if it is a
/// Store app that had not said which one it is yet.
fn again(known: &Window) -> Window {
    let hwnd = HWND(known.hwnd as _);
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    if process != known.process || known.aumid.is_empty() && known.exe.ends_with("ApplicationFrameHost.exe") {
        return describe(hwnd);
    }
    let mut title = [0u16; 256];
    unsafe { GetWindowTextW(hwnd, &mut title) };
    Window { title: text(&title), ..known.clone() }
}

/// Every window for the dock, oldest first so that icons keep their place.
pub fn windows(known: &[Window]) -> Vec<Window> {
    unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
        if belongs(hwnd) {
            unsafe { (*(list.0 as *mut Vec<isize>)).push(hwnd.0 as isize) };
        }
        true.into()
    }
    let mut open: Vec<isize> = vec![];
    unsafe { _ = EnumWindows(Some(each), LPARAM(&mut open as *mut _ as isize)) };
    let mut out: Vec<Window> = known.iter().filter(|w| open.contains(&w.hwnd)).map(again).collect();
    out.extend(open.iter().filter(|h| !known.iter().any(|w| w.hwnd == **h)).map(|&h| describe(HWND(h as _))));
    out
}

pub fn open(path: &str) {
    let path = HSTRING::from(path);
    unsafe { ShellExecuteW(None, w!("open"), &path, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

pub enum Switch {
    Minimise(HWND),
    Show(HWND),
}

/// Click on a running app: bring it forward; if it already is, minimise; with several windows, go round them.
pub fn switch(windows: &[isize], last_front: isize) -> Option<Switch> {
    let handle = |h: isize| HWND(h as _);
    let front = windows.iter().position(|&w| w == last_front);
    Some(match front {
        Some(i) if windows.len() == 1 && !unsafe { IsIconic(handle(windows[i])) }.as_bool() => Switch::Minimise(handle(windows[i])),
        Some(i) => Switch::Show(handle(windows[(i + 1) % windows.len()])),
        None => Switch::Show(handle(*windows.first()?)),
    })
}

/// Asynchronous calls, so that a hung app cannot hang the dock.
pub fn minimise(window: HWND) {
    unsafe { _ = ShowWindowAsync(window, SW_MINIMIZE) };
}

pub fn show(window: HWND) {
    unsafe {
        if IsIconic(window).as_bool() {
            _ = ShowWindowAsync(window, SW_RESTORE);
        }
        _ = SetForegroundWindow(window);
    }
}

/// Asks, like the close button does; the app may still ask to save.
pub fn close(window: isize) {
    unsafe { _ = PostMessageW(Some(HWND(window as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(exe: &str, aumid: &str) -> Window {
        Window { hwnd: 1, exe: exe.into(), aumid: aumid.into(), title: "t".into(), process: 1 }
    }

    #[test]
    fn pins_recognise_their_windows() {
        let program = Pin::read(r"C:\Apps\Editor.exe");
        assert!(program.owns(&window(r"c:\apps\editor.EXE", "")));
        assert!(!program.owns(&window(r"C:\Apps\Other.exe", "")));
        let store = Pin::read(r"shell:AppsFolder\Vendor.App_1!main");
        let host = r"C:\Windows\System32\ApplicationFrameHost.exe";
        assert!(store.owns(&window(host, "Vendor.App_1!main")));
        // two Store apps share their host program and must not be mistaken for each other
        assert!(!store.owns(&window(host, "Vendor.Other_1!main")));
    }
}
