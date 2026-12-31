//! Dock2: a dock at the bottom of the screen that stands in for the Windows taskbar.
#![windows_subsystem = "windows"]

mod apps;
mod genie;
mod motion;
mod render;
mod taskbar;

use apps::{Pin, Switch, Window};
use genie::{Area, Genie};
use std::collections::HashMap;
use motion::{Magnify, Slot, Spring};
use render::{Renderer, rect, rgba};
use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, s, w};

// sizes in pixels at 100% scaling
const ICON: f32 = 50.0;
const GAP: f32 = 8.0;
const PAD: f32 = 9.0;
const MARGIN: f32 = 8.0;
const DIVIDER: f32 = 9.0;
const MOST: f32 = 1.65;
const REACH: f32 = 150.0;
const BOUNCE: f32 = 20.0;
const LABEL: f32 = 28.0;
/// The window is as tall as the highest thing it ever draws: a grown, bouncing icon and its name.
const HEIGHT: f32 = MARGIN + PAD + ICON * MOST + BOUNCE + LABEL + 14.0;
const PILL: f32 = ICON + PAD * 2.0;
/// How long the dock stays up, over a window, after the mouse has left it.
const LINGER_MS: u128 = 500;

enum Event {
    Move(f32, f32),
    Leave,
    Press(f32, f32),
    Click(f32, f32),
    /// A window has just been minimised, by us or by its own button.
    Minimised(isize),
    Middle(f32, f32),
    Menu(f32, f32),
    Quit,
    /// Explorer started again, and the taskbar with it.
    Explorer,
    Screen,
}

thread_local! {
    static EVENTS: RefCell<Vec<Event>> = const { RefCell::new(Vec::new()) };
}
/// Some window somewhere opened, closed or changed.
static CHANGED: AtomicBool = AtomicBool::new(true);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, PartialEq)]
enum What {
    Start,
    App { key: String, pin: Option<usize>, windows: Vec<isize> },
    Divider,
    QuickSettings,
    Notifications,
    /// The safety button: close Dock2 and have the Windows taskbar back.
    Exit,
}

struct Item {
    what: What,
    name: String,
    icon: String,
    /// 0 to 1 while it makes room for itself.
    grow: Spring,
    launched: Option<Instant>,
    /// When it was last clicked, for the feedback.
    clicked: Option<Instant>,
}

/// How long the feedback after a click lasts, in seconds.
const FEEDBACK: f32 = 0.7;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--guard") => return guard(args.get(2).and_then(|p| p.parse().ok()).unwrap_or(0)),
        Some("--restore") => return taskbar::restore(),
        _ => {}
    }
    unsafe {
        let _only_one = CreateMutexW(None, false, w!("Local\\Dock2"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    // without a guard a crash could leave no taskbar, so no guard means no hiding
    let guarded = std::env::current_exe().and_then(|exe| {
        let id = std::process::id().to_string();
        std::process::Command::new(exe).args(["--guard", &id]).creation_flags(CREATE_NO_WINDOW.0).spawn()
    });
    let keep_taskbar = args.iter().any(|a| a == "--keep-taskbar") || guarded.is_err();
    if let Err(error) = run(keep_taskbar) {
        taskbar::restore();
        let text = HSTRING::from(format!("Dock2 no ha podido arrancar; la barra de tareas sigue como estaba.\n\n{error}"));
        unsafe { MessageBoxW(None, &text, w!("Dock2"), MB_ICONWARNING) };
        return;
    }
    taskbar::restore();
}

/// A second process whose only job is to outlive the dock and give the taskbar back.
fn guard(pid: u32) {
    unsafe {
        if let Ok(dock) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            WaitForSingleObject(dock, INFINITE);
        }
    }
    taskbar::restore();
}

struct Screen {
    area: RECT,
    scale: f32,
}

fn screen() -> Screen {
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut same) = (96, 96);
        _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        Screen { area: info.rcMonitor, scale: dpi as f32 / 96.0 }
    }
}

fn light_theme() -> bool {
    let (mut light, mut len) = (0u32, 4u32);
    unsafe {
        _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut light as *mut u32 as _),
            Some(&mut len),
        );
    }
    light != 0
}

/// Blurs what is behind a window. Windows has no documented way for a window that never takes the focus,
/// so this asks the function the shell itself uses; where it is missing the dock is just more opaque.
fn acrylic(hwnd: HWND, tint: u32) -> bool {
    #[repr(C)]
    struct Accent {
        state: u32,
        flags: u32,
        colour: u32,
        animation: u32,
    }
    #[repr(C)]
    struct Data {
        attribute: u32,
        data: *const Accent,
        size: usize,
    }
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return false };
        let Some(address) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else { return false };
        let set: unsafe extern "system" fn(HWND, *const Data) -> BOOL = std::mem::transmute(address);
        let accent = Accent { state: 4, flags: 0, colour: tint, animation: 0 };
        set(hwnd, &Data { attribute: 19, data: &accent, size: size_of::<Accent>() }).as_bool()
    }
}

fn register(class: PCWSTR, proc: WNDPROC) {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default().into();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: proc, lpszClassName: class, hInstance: instance, hCursor: cursor, ..Default::default() });
    }
}

struct Dock {
    hwnd: HWND,
    backdrop: HWND,
    renderer: Renderer,
    screen: Screen,
    light: bool,
    blurred: bool,
    pins: Vec<Pin>,
    windows: Vec<Window>,
    items: Vec<Item>,
    widths: Vec<f32>,
    slots: Vec<Slot>,
    mouse: f32,
    hovering: bool,
    hover: Spring,
    /// The window the user was last in; clicking the dock must not count.
    front: isize,
    region: RECT,
    pill: RECT,
    hidden: bool,
    /// Slid out of the way of the window in front: 0 up, 1 down.
    tuck: Spring,
    tucked: bool,
    touched: Instant,
    /// The item the button is held down on.
    pressed: Option<usize>,
    stage: HWND,
    genie: Option<Genie>,
    /// Where each window was last seen, to pour it out of the icon to the same place.
    places: HashMap<isize, RECT>,
    /// Play the lamp effect: only when Windows' own animation is out of the way.
    lamp: bool,
}

impl Dock {
    fn height(&self) -> i32 {
        (HEIGHT * self.screen.scale).ceil() as i32
    }

    /// How far down the dock is right now.
    fn drop(&self) -> f32 {
        self.tuck.x * (PILL + MARGIN + 6.0) * self.screen.scale
    }

    /// Whether the window in front reaches where the dock sits. The dock reserves no space, so that windows
    /// get the whole screen; it gets out of their way instead.
    fn covered(&self) -> bool {
        unsafe {
            let front = GetForegroundWindow();
            if front.is_invalid() || front == self.hwnd || !IsWindowVisible(front).as_bool() || IsIconic(front).as_bool() {
                return false;
            }
            if is_desktop(front) {
                return false;
            }
            let mut r = RECT::default();
            // the frame as seen, without the invisible resize border around it
            let size = size_of::<RECT>() as u32;
            if DwmGetWindowAttribute(front, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, size).is_err()
                && GetWindowRect(front, &mut r).is_err()
            {
                return false;
            }
            let area = self.screen.area;
            let top = area.bottom - ((PILL + MARGIN) * self.screen.scale) as i32;
            r.bottom > top && r.top < area.bottom && r.right > self.pill.left && r.left < self.pill.right
        }
    }

    fn place(&mut self) -> windows::core::Result<()> {
        let area = self.screen.area;
        let (width, height) = (area.right - area.left, self.height());
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), area.left, area.bottom - height, width, height, SWP_NOACTIVATE)? };
        if self.renderer.size() != (width as u32, height as u32) {
            self.renderer = Renderer::new(self.hwnd, width as u32, height as u32, self.screen.scale)?;
        }
        (self.region, self.pill) = Default::default();
        Ok(())
    }

    /// Whether a height in the window is on the dock or on a grown icon, rather than the air above.
    fn over(&self, y: f32) -> bool {
        y >= self.height() as f32 - (MARGIN + PAD + ICON * MOST) * self.screen.scale
    }

    /// Rebuilds the list of icons, keeping the animation state of those that stay. True when it shows.
    fn refresh(&mut self) -> bool {
        let open: Vec<isize> = self.windows.iter().map(|w| w.hwnd).collect();
        self.windows = apps::windows(&self.windows);
        let mut next: Vec<(What, String, String)> = vec![(What::Start, "Inicio".into(), String::new())];
        let mut taken = vec![false; self.windows.len()];
        for (i, pin) in self.pins.iter().enumerate() {
            let mine: Vec<isize> = self
                .windows
                .iter()
                .zip(&mut taken)
                .filter(|(w, taken)| !**taken && pin.owns(w))
                .map(|(w, taken)| {
                    *taken = true;
                    w.hwnd
                })
                .collect();
            next.push((What::App { key: pin.path.clone(), pin: Some(i), windows: mine }, pin.name.clone(), pin.path.clone()));
        }
        // open apps that are not pinned, after a divider
        let mut others: Vec<(String, Vec<isize>, &Window)> = vec![];
        for (window, _) in self.windows.iter().zip(&taken).filter(|(_, taken)| !**taken) {
            let key = if window.aumid.is_empty() { window.exe.to_lowercase() } else { window.aumid.clone() };
            match others.iter_mut().find(|o| o.0 == key) {
                Some(other) => other.1.push(window.hwnd),
                None => others.push((key, vec![window.hwnd], window)),
            }
        }
        if !others.is_empty() {
            next.push((What::Divider, String::new(), String::new()));
        }
        for (key, windows, window) in others {
            let icon = if window.aumid.contains('!') { format!("shell:AppsFolder\\{}", window.aumid) } else { window.exe.clone() };
            next.push((What::App { key, pin: None, windows }, apps::app_name(window), icon));
        }
        next.push((What::Divider, String::new(), String::new()));
        next.push((What::QuickSettings, "Ajustes rápidos".into(), String::new()));
        next.push((What::Notifications, "Notificaciones y calendario".into(), String::new()));
        next.push((What::Exit, "Cerrar Dock2 y volver a la barra de Windows".into(), String::new()));

        let same_dock = next.len() == self.items.len()
            && next.iter().zip(&self.items).all(|((what, name, icon), o)| *what == o.what && *name == o.name && *icon == o.icon);
        // the dots also depend on which windows there are
        if same_dock && self.windows.iter().map(|w| w.hwnd).eq(open) {
            return false;
        }
        let first = self.items.is_empty();
        let mut old = std::mem::take(&mut self.items);
        self.items = next
            .into_iter()
            .map(|(what, name, icon)| {
                let same = old.iter().position(|o| match (&o.what, &what) {
                    (What::App { key: a, .. }, What::App { key: b, .. }) => a == b,
                    (a, b) => a == b,
                });
                let (grow, mut launched, clicked) = match same {
                    Some(i) => {
                        let o = old.remove(i);
                        (o.grow, o.launched, o.clicked)
                    }
                    None => (Spring::at(if first { 1.0 } else { 0.0 }), None, None),
                };
                if matches!(&what, What::App { windows, .. } if !windows.is_empty()) {
                    launched = None; // it has arrived
                }
                Item { what, name, icon, grow, launched, clicked }
            })
            .collect();
        true
    }

    /// Which item is at a point of our window.
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let s = self.screen.scale;
        let base = self.height() as f32 - (MARGIN + PAD) * s + self.drop();
        let gap = GAP * s / 2.0;
        self.slots.iter().position(|slot| {
            x >= slot.left - gap && x <= slot.left + slot.width + gap && y >= base - ICON * s * slot.scale - PAD * s
        })
    }

    /// Remembers where a window is, while it is still there to ask.
    fn remember(&mut self, window: HWND) {
        unsafe {
            let mut r = RECT::default();
            let size = size_of::<RECT>() as u32;
            if !window.is_invalid()
                && !IsIconic(window).as_bool()
                && DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, size).is_ok()
            {
                self.places.insert(window.0 as isize, r);
            }
        }
    }

    /// Where a window is, or was before it was minimised.
    fn place_of(&self, window: HWND) -> Option<RECT> {
        if let Some(seen) = self.places.get(&(window.0 as isize)) {
            return Some(*seen);
        }
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(window, &mut placement).ok()? };
        let maximised = placement.flags.contains(WPF_RESTORETOMAXIMIZED) || placement.showCmd == SW_MAXIMIZE.0 as u32;
        Some(if maximised { self.screen.area } else { placement.rcNormalPosition })
    }

    /// Starts pouring a window into its icon, or out of it. False when there is nothing to show.
    fn pour(&mut self, window: HWND, out: bool) -> bool {
        if !self.lamp {
            return false;
        }
        // "hidden" may be left over from the window that is just leaving
        if self.hidden {
            if self.fullscreen() {
                return false;
            }
            self.show(true);
        }
        let Some(index) = self.items.iter().position(|i| matches!(&i.what, What::App { windows, .. } if windows.contains(&(window.0 as isize))))
        else {
            return false;
        };
        let (Some(&slot), Some(place)) = (self.slots.get(index), self.place_of(window)) else { return false };
        let s = self.screen.scale;
        let area = self.screen.area;
        // the dock comes up to meet it, so aim where the icon is when fully raised
        let bottom = (area.bottom - area.top) as f32 - (MARGIN + PAD) * s;
        let icon = Area { left: slot.left, top: bottom - ICON * s, right: slot.left + slot.width, bottom };
        let from = Area {
            left: (place.left - area.left) as f32,
            top: (place.top - area.top) as f32,
            right: (place.right - area.left) as f32,
            bottom: (place.bottom - area.top) as f32,
        };
        self.genie = None; // the old one lets go of the stage first
        self.genie = Genie::start(self.stage, self.backdrop, window, from, icon, out);
        // stay up while it plays
        self.touched = Instant::now() + std::time::Duration::from_secs_f32(genie::SECONDS);
        self.tucked = false;
        self.genie.is_some()
    }

    fn click(&mut self, index: usize, new: bool) {
        let front = self.front;
        let item = &mut self.items[index];
        item.clicked = Some(Instant::now());
        match &item.what {
            What::Start => keys(&[VK_LWIN]),
            What::QuickSettings => keys(&[VK_LWIN, VIRTUAL_KEY(b'A' as u16)]),
            What::Notifications => keys(&[VK_LWIN, VIRTUAL_KEY(b'N' as u16)]),
            What::Divider => {}
            What::Exit => unsafe { PostQuitMessage(0) },
            What::App { windows, .. } => {
                if windows.is_empty() || new {
                    apps::open(&item.icon);
                    item.launched = Some(Instant::now());
                } else {
                    match apps::switch(windows, front) {
                        Some(Switch::Minimise(window)) => {
                            self.remember(window);
                            apps::minimise(window);
                        }
                        // a minimised window pours out first and is restored when it has arrived
                        Some(Switch::Show(window)) => {
                            if !(unsafe { IsIconic(window) }.as_bool() && self.pour(window, true)) {
                                apps::show(window);
                            }
                        }
                        None => {}
                    }
                }
            }
        }
    }

    /// The right-click menu. It runs its own message loop, so nothing may be borrowed across it.
    fn menu(&mut self, index: Option<usize>) {
        const PIN: usize = 1;
        const OPEN: usize = 2;
        const CLOSE: usize = 3;
        const QUIT: usize = 4;
        let app = index.and_then(|i| match &self.items[i].what {
            What::App { pin, windows, .. } => Some((*pin, windows.clone(), self.items[i].icon.clone())),
            _ => None,
        });
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            if let Some((pin, windows, _)) = &app {
                _ = AppendMenuW(menu, MF_STRING, OPEN, w!("Abrir otra ventana"));
                let label = if pin.is_some() { w!("Quitar del Dock") } else { w!("Mantener en el Dock") };
                _ = AppendMenuW(menu, MF_STRING, PIN, label);
                if !windows.is_empty() {
                    _ = AppendMenuW(menu, MF_STRING, CLOSE, w!("Cerrar"));
                }
                _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Salir de Dock2 (Ctrl+Alt+Q)"));
            let mut at = POINT::default();
            _ = GetCursorPos(&mut at);
            _ = SetForegroundWindow(self.hwnd); // or the menu would not close when clicking elsewhere
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN;
            let picked = TrackPopupMenu(menu, flags, at.x, at.y, None, self.hwnd, None).0 as usize;
            _ = DestroyMenu(menu);
            match (picked, app) {
                (QUIT, _) => PostQuitMessage(0),
                (OPEN, Some((_, _, path))) => apps::open(&path),
                (CLOSE, Some((_, windows, _))) => windows.iter().for_each(|&w| apps::close(w)),
                (PIN, Some((pin, windows, _))) => {
                    match pin {
                        Some(i) => _ = self.pins.remove(i),
                        None => {
                            if let Some(window) = self.windows.iter().find(|w| windows.contains(&w.hwnd)) {
                                self.pins.push(apps::pin_of(window));
                            }
                        }
                    }
                    apps::save_pins(&self.pins);
                    CHANGED.store(true, Relaxed);
                }
                _ => {}
            }
        }
    }

    /// Moves everything on by `dt` seconds and draws it. True while something is still moving.
    fn frame(&mut self, dt: f32) -> windows::core::Result<bool> {
        let s = self.screen.scale;
        let target = self.hovering as u8 as f32;
        self.hover.step(target, 18.0, dt);
        let down = self.tucked as u8 as f32;
        self.tuck.step(down, 16.0, dt);
        let mut moving = !self.hover.still(target) || !self.tuck.still(down);
        self.widths.clear();
        for item in &mut self.items {
            item.grow.step(1.0, 16.0, dt);
            moving |= !item.grow.still(1.0);
            // a launch that shows no window stops bouncing after a while
            if item.launched.is_some_and(|t| t.elapsed().as_secs_f32() > 6.0) {
                item.launched = None;
            }
            moving |= item.launched.is_some();
            if item.clicked.is_some_and(|t| t.elapsed().as_secs_f32() > FEEDBACK) {
                item.clicked = None;
                moving = true; // one last picture, at rest
            }
            moving |= item.clicked.is_some();
            let width = if item.what == What::Divider { DIVIDER } else { ICON };
            self.widths.push(width * s * item.grow.x);
        }
        let middle = (self.screen.area.right - self.screen.area.left) as f32 / 2.0;
        let magnify = Magnify { mouse: self.mouse, reach: REACH * s, most: MOST, amount: self.hover.x };
        motion::layout(&self.widths, GAP * s, middle, &magnify, &mut self.slots);
        // dividers make room but do not grow
        for (slot, item) in self.slots.iter_mut().zip(&self.items) {
            if item.what == What::Divider {
                slot.scale = 1.0;
            }
        }
        let (Some(first), Some(last)) = (self.slots.first(), self.slots.last()) else { return Ok(false) };

        let height = self.height() as f32;
        let (left, right) = (first.left - PAD * s, last.left + last.width + PAD * s);
        let drop = self.drop();
        let pill = rect(left, height - (MARGIN + PILL) * s + drop, right - left, PILL * s);
        let base = height - (MARGIN + PAD) * s + drop;
        let radius = 18.0 * s;
        self.shape(pill, radius);

        let (ground, rim, ink) = if self.light { (0xF4F6FA, 0xFFFFFF, 0x15181E) } else { (0x1B1E26, 0xFFFFFF, 0xF4F6F9) };
        self.renderer.begin();
        self.renderer.fill(pill, radius, rgba(ground, if self.blurred { 0.28 } else { 0.88 }));
        let inset = rect(pill.left + 0.5, pill.top + 0.5, pill.right - pill.left - 1.0, pill.bottom - pill.top - 1.0);
        self.renderer.stroke(inset, radius, s, rgba(rim, if self.light { 0.75 } else { 0.22 }));

        let pointed = self.hovering.then(|| self.at(self.mouse, height - (MARGIN + PILL / 2.0) * s + drop)).flatten();
        for (i, (item, slot)) in self.items.iter().zip(&self.slots).enumerate() {
            let full = ICON * s * slot.scale * item.grow.x;
            let since = item.clicked.map(|t| t.elapsed().as_secs_f32());
            // held down it shrinks; let go, it springs back and hops
            let held = self.pressed == Some(i);
            let squeeze = if held { 0.82 } else { since.map_or(1.0, motion::pop) };
            let lift = match item.launched {
                Some(t) => motion::bounce(t.elapsed().as_secs_f32()) * BOUNCE * s,
                None => since.map_or(0.0, motion::hop) * BOUNCE * 0.7 * s,
            };
            let size = full * squeeze;
            let area = rect(slot.left + (full - size) / 2.0, base - (full + size) / 2.0 - lift, size, size);
            // a ring of light that spreads from the click
            if let Some(t) = since.filter(|t| *t < 0.45 && item.what != What::Divider) {
                let spread = t / 0.45;
                let grow = (3.0 + 13.0 * (1.0 - (1.0 - spread).powi(3))) * s;
                let ring = rect(area.left - grow, area.top - grow, size + grow * 2.0, size + grow * 2.0);
                self.renderer.stroke(ring, size * 0.24 + grow, 2.0 * s * (1.0 - spread), rgba(ink, 0.7 * (1.0 - spread)));
            }
            match &item.what {
                What::Divider => {
                    let x = slot.left + slot.width / 2.0;
                    self.renderer.fill(rect(x - s / 2.0, pill.top + 12.0 * s, s, (PILL - 24.0) * s), 0.0, rgba(ink, 0.22));
                }
                What::Start => {
                    self.renderer.fill(area, size * 0.24, rgba(0x0A6CD6, 1.0));
                    let (square, gap) = (size * 0.21, size * 0.035);
                    let (cx, cy) = (area.left + size / 2.0, area.top + size / 2.0);
                    for (dx, dy) in [(-1.0, -1.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 0.0)] {
                        // two squares and the gap between them, around the middle
                        let x = cx + dx * (square + gap) + gap / 2.0;
                        let y = cy + dy * (square + gap) + gap / 2.0;
                        self.renderer.fill(rect(x, y, square, square), s, rgba(0xFFFFFF, 1.0));
                    }
                }
                What::QuickSettings | What::Notifications | What::Exit => {
                    let (glyph, plate, colour) = match item.what {
                        What::QuickSettings => ("\u{E713}", rgba(ink, 0.10), rgba(ink, 0.95)),
                        What::Notifications => ("\u{EA8F}", rgba(ink, 0.10), rgba(ink, 0.95)),
                        _ => ("\u{E7E8}", rgba(0xD93A3A, 0.90), rgba(0xFFFFFF, 1.0)),
                    };
                    self.renderer.fill(area, size * 0.24, plate);
                    self.renderer.symbol(glyph, area, slot.scale, colour);
                }
                What::App { windows, .. } => {
                    self.renderer.icon(&item.icon, area);
                    if held {
                        self.renderer.fill(area, size * 0.24, rgba(0x000000, 0.22));
                    }
                    if !windows.is_empty() {
                        let active = windows.contains(&self.front);
                        let dot = if active { 3.0 } else { 2.0 };
                        self.renderer.dot(area.left + size / 2.0, base + PAD * s * 0.55, dot * s, rgba(ink, if active { 1.0 } else { 0.65 }));
                    }
                }
            }
            if pointed == Some(i) && !item.name.is_empty() {
                let width = self.renderer.label_width(&item.name).min(320.0 * s) + 22.0 * s;
                let x = (slot.left + slot.width / 2.0 - width / 2.0).clamp(4.0, middle * 2.0 - width - 4.0);
                let tag = rect(x, area.top - (LABEL + 8.0) * s, width, LABEL * s);
                self.renderer.fill(tag, 9.0 * s, rgba(ground, 0.94 * self.hover.x));
                self.renderer.stroke(tag, 9.0 * s, s, rgba(rim, 0.25 * self.hover.x));
                self.renderer.label(&item.name, tag, rgba(ink, self.hover.x));
            }
        }
        self.renderer.end()?;
        Ok(moving)
    }

    /// Keeps the blurred plate under the dock, and limits where our window catches the mouse.
    fn shape(&mut self, pill: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F, radius: f32) {
        let top = self.screen.area.bottom - self.height();
        let plate = RECT {
            left: self.screen.area.left + pill.left.round() as i32,
            top: top + pill.top.round() as i32,
            right: self.screen.area.left + pill.right.round() as i32,
            bottom: top + pill.bottom.round() as i32,
        };
        // at rest only the dock itself takes clicks; while hovered, also the room icons grow into; and once
        // out of the way, just the screen's edge under it, to call it back
        let region = if self.tucked && self.tuck.x > 0.98 {
            RECT { left: pill.left as i32, top: self.height() - 2, right: pill.right.ceil() as i32, bottom: self.height() }
        } else if self.hover.x > 0.0 || self.items.iter().any(|i| i.launched.is_some()) {
            RECT { left: pill.left as i32 - 40, top: 0, right: pill.right as i32 + 40, bottom: self.height() }
        } else {
            RECT { left: pill.left as i32, top: pill.top as i32, right: pill.right.ceil() as i32, bottom: self.height() }
        };
        unsafe {
            if region != self.region {
                self.region = region;
                // the window owns the region from here on
                SetWindowRgn(self.hwnd, Some(CreateRectRgn(region.left, region.top, region.right, region.bottom)), false);
            }
            if plate != self.pill {
                self.pill = plate;
                // never past the bottom edge, where another screen may be
                let (w, h) = (plate.right - plate.left, (plate.bottom.min(self.screen.area.bottom) - plate.top).max(0));
                let round = (radius * 2.0) as i32;
                _ = SetWindowPos(self.backdrop, Some(self.hwnd), plate.left, plate.top, w, h, SWP_NOACTIVATE);
                SetWindowRgn(self.backdrop, Some(CreateRoundRectRgn(0, 0, w + 1, h + 1, round, round)), true);
            }
        }
    }

    /// Gone altogether while something fills the screen: a game, a video, a presentation.
    fn fullscreen(&self) -> bool {
        unsafe {
            let front = GetForegroundWindow();
            // the desktop covers the screen too
            if front.is_invalid() || is_desktop(front) {
                return false;
            }
            // a maximised window fills the screen too, now that no space is reserved, but it is still a window
            let style = GetWindowLongPtrW(front, GWL_STYLE) as u32;
            // apps that draw their own title bar keep at least one of these; a borderless game keeps none
            if IsZoomed(front).as_bool() && style & (WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0) != 0 {
                return false;
            }
            let mut r = RECT::default();
            let a = self.screen.area;
            GetWindowRect(front, &mut r).is_ok() && r.left <= a.left && r.top <= a.top && r.right >= a.right && r.bottom >= a.bottom
        }
    }

    fn show(&mut self, show: bool) {
        self.hidden = !show;
        let how = if show { SW_SHOWNA } else { SW_HIDE };
        unsafe {
            _ = ShowWindow(self.backdrop, how);
            _ = ShowWindow(self.hwnd, how);
        }
    }
}

fn is_desktop(hwnd: HWND) -> bool {
    let mut class = [0u16; 32];
    let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    matches!(String::from_utf16_lossy(&class[..n]).as_str(), "Progman" | "WorkerW")
}

/// Presses keys together and lets them go, as if typed.
fn keys(all: &[VIRTUAL_KEY]) {
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() },
        },
    };
    let inputs: Vec<INPUT> = all.iter().map(|&k| key(k, false)).chain(all.iter().rev().map(|&k| key(k, true))).collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn run(keep_taskbar: bool) -> windows::core::Result<()> {
    register(w!("Dock2"), Some(wndproc));
    register(w!("Dock2Backdrop"), Some(backdrop_proc));
    let screen = screen();
    let (width, height) = (screen.area.right - screen.area.left, (HEIGHT * screen.scale).ceil() as i32);
    let base = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let make = |class, style, y: i32, w: i32, h: i32| unsafe {
        CreateWindowExW(style, class, w!("Dock2"), WS_POPUP, screen.area.left, y, w, h, None, None, None, None)
    };
    let backdrop = make(w!("Dock2Backdrop"), base | WS_EX_TRANSPARENT, screen.area.bottom, 1, 1)?;
    let hwnd = make(w!("Dock2"), base | WS_EX_NOREDIRECTIONBITMAP, screen.area.bottom - height, width, height)?;
    let light = light_theme();
    let renderer = Renderer::new(hwnd, width as u32, height as u32, screen.scale)?;
    let stage = Genie::stage(screen.area)?;
    // 0xAABBGGRR
    let blurred = acrylic(backdrop, if light { 0x30FAF6F4 } else { 0x40261E1B });

    let mut dock = Dock {
        hwnd,
        backdrop,
        renderer,
        screen,
        light,
        blurred,
        pins: apps::load_pins(),
        windows: vec![],
        items: vec![],
        widths: vec![],
        slots: vec![],
        mouse: 0.0,
        hovering: false,
        hover: Spring::default(),
        front: 0,
        region: RECT::default(),
        pill: RECT::default(),
        hidden: false,
        tuck: Spring::default(),
        tucked: false,
        touched: Instant::now(),
        pressed: None,
        stage,
        genie: None,
        places: HashMap::new(),
        lamp: false,
    };
    unsafe {
        let square = DWMWCP_DONOTROUND;
        _ = DwmSetWindowAttribute(backdrop, DWMWA_WINDOW_CORNER_PREFERENCE, &square as *const _ as _, 4);
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Relaxed);
        // another app may own the shortcut; the right-click menu still quits
        _ = RegisterHotKey(Some(hwnd), 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 'Q' as u32);
        for (from, to) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
            (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
        ] {
            SetWinEventHook(from, to, None, Some(changed), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        _ = ShowWindow(backdrop, SW_SHOWNA);
        _ = ShowWindow(hwnd, SW_SHOWNA);
    }
    let hiding = !keep_taskbar && taskbar::hide();
    if hiding && taskbar::animates() {
        taskbar::silence_animation();
        dock.lamp = !taskbar::animates();
    }

    let (mut last, mut checked, mut refreshed) = (Instant::now(), Instant::now(), Instant::now());
    let mut draw = true;
    let mut clock = Instant::now();
    let result = 'run: loop {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'run Ok(());
                }
                _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        for event in EVENTS.take() {
            draw = true;
            match event {
                Event::Move(x, y) => (dock.mouse, dock.hovering) = (x, dock.over(y)),
                Event::Leave => (dock.hovering, dock.pressed) = (false, None),
                Event::Press(x, y) => dock.pressed = dock.at(x, y),
                Event::Click(x, y) => {
                    dock.pressed = None;
                    if let Some(i) = dock.at(x, y) {
                        dock.click(i, false);
                    }
                }
                Event::Minimised(window) => {
                    // one already pouring out of the icon is not interrupted
                    if !dock.genie.as_ref().is_some_and(|g| g.out && g.target.0 as isize == window) {
                        dock.pour(HWND(window as _), false);
                    }
                }
                Event::Middle(x, y) => {
                    if let Some(i) = dock.at(x, y) {
                        dock.click(i, true);
                    }
                }
                Event::Menu(x, y) => {
                    let index = dock.at(x, y);
                    dock.menu(index);
                }
                Event::Quit => unsafe { PostQuitMessage(0) },
                Event::Explorer => {
                    if hiding {
                        taskbar::hide();
                    }
                }
                Event::Screen => {
                    dock.screen = self::screen();
                    if let Err(e) = dock.place() {
                        break 'run Err(e);
                    }
                }
            }
        }
        let foreground = unsafe { GetForegroundWindow() };
        dock.remember(foreground);
        let front = foreground.0 as isize;
        if front != dock.front && dock.windows.iter().any(|w| w.hwnd == front) {
            (dock.front, draw) = (front, true);
        }
        // windows change in bursts, so collect a moment's worth
        if CHANGED.load(Relaxed) && refreshed.elapsed().as_millis() >= 100 {
            CHANGED.store(false, Relaxed);
            draw |= dock.refresh();
            refreshed = Instant::now();
        }
        if checked.elapsed().as_millis() >= 400 {
            checked = Instant::now();
            if hiding {
                taskbar::keep_hidden();
            }
            let full = dock.fullscreen();
            if !full {
                // others raise themselves above us; take the place back
                unsafe { _ = SetWindowPos(dock.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
            }
            if full != dock.hidden {
                dock.show(!full);
                (dock.pill, draw) = (RECT::default(), true);
            }
            // windows that never came to the front need a known place too
            for i in 0..dock.windows.len() {
                dock.remember(HWND(dock.windows[i].hwnd as _));
            }
            dock.places.retain(|hwnd, _| unsafe { IsWindow(Some(HWND(*hwnd as _))) }.as_bool());
            let light = light_theme();
            if light != dock.light {
                dock.light = light;
                dock.blurred = acrylic(dock.backdrop, if light { 0x30FAF6F4 } else { 0x40261E1B });
                draw = true;
            }
        }
        if dock.hovering {
            dock.touched = Instant::now();
        }
        let away = !dock.hovering
            && dock.touched.elapsed().as_millis() >= LINGER_MS
            && dock.items.iter().all(|i| i.launched.is_none())
            && dock.covered();
        if away != dock.tucked {
            (dock.tucked, draw) = (away, true);
        }
        if draw && !dock.hidden {
            let dt = last.elapsed().as_secs_f32().min(0.05);
            last = Instant::now();
            match dock.frame(dt.max(0.001)) {
                Ok(moving) => draw = moving,
                Err(_) => {
                    // the graphics device was reset: build everything again, once it is back
                    let (w, h) = dock.renderer.size();
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    match Renderer::new(dock.hwnd, w, h, dock.screen.scale) {
                        Ok(renderer) => dock.renderer = renderer,
                        Err(e) => break 'run Err(e),
                    }
                }
            }
        }
        if let Some(genie) = &mut dock.genie {
            // the dock's own frame already waited for the screen; on its own, wait here
            if !draw {
                unsafe { _ = DwmFlush() };
                last = Instant::now();
            }
            if genie.step(clock.elapsed().as_secs_f32().min(0.05)) {
                if genie.out {
                    apps::show(genie.target);
                }
                dock.genie = None;
            }
            clock = Instant::now();
            continue;
        }
        clock = Instant::now();
        if !draw || dock.hidden {
            // nothing moves: sleep until a message, or a moment later for the periodic checks
            let wait = if CHANGED.load(Relaxed) { 30 } else { 250 };
            unsafe { MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT) };
            last = Instant::now();
        }
    };
    result
}

unsafe extern "system" fn changed(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if event == EVENT_SYSTEM_MINIMIZESTART {
        push(Event::Minimised(hwnd.0 as isize));
    }
    // only whole windows, not the buttons and text inside them
    if object == OBJID_WINDOW.0 && !hwnd.is_invalid() && unsafe { GetAncestor(hwnd, GA_ROOT) } == hwnd {
        CHANGED.store(true, Relaxed);
    } else if object == OBJID_WINDOW.0 && unsafe { !IsWindow(Some(hwnd)).as_bool() } {
        CHANGED.store(true, Relaxed);
    }
}

unsafe extern "system" fn backdrop_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn push(event: Event) {
    EVENTS.with_borrow_mut(|e| e.push(event));
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = || ((lp.0 & 0xFFFF) as i16 as f32, (lp.0 >> 16 & 0xFFFF) as i16 as f32);
    match msg {
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            unsafe { _ = TrackMouseEvent(&mut track) };
            push(Event::Move(at().0, at().1));
        }
        WM_MOUSELEAVE => push(Event::Leave),
        WM_LBUTTONDOWN => push(Event::Press(at().0, at().1)),
        WM_LBUTTONUP => push(Event::Click(at().0, at().1)),
        WM_MBUTTONUP => push(Event::Middle(at().0, at().1)),
        WM_RBUTTONUP => push(Event::Menu(at().0, at().1)),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_HOTKEY | WM_CLOSE => push(Event::Quit),
        // Windows may end us as soon as this returns, so give the taskbar back right here
        WM_ENDSESSION if wp.0 != 0 => taskbar::restore(),
        WM_DISPLAYCHANGE | WM_DPICHANGED => push(Event::Screen),
        _ if msg == TASKBAR_CREATED.load(Relaxed) && msg != 0 => push(Event::Explorer),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
