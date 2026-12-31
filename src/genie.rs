//! The lamp effect: a window pours into its icon, or out of it.
//!
//! The window's live thumbnail is shown many times over, each time cut to one thin band, and every band is
//! placed and narrowed on its own. Windows' compositor does the drawing: no pixel is ever copied by us.

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const BANDS: usize = 100;
pub const SECONDS: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Clone, Copy)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where band `i` is when `p` of the way (0 the window, 1 gone into the icon). First the lower edge is drawn
/// down into the icon while the sides curve into a funnel, then the rest follows through it.
pub fn band(i: usize, count: usize, p: f32, window: Area, icon: Area) -> Band {
    let pinch = smooth(p / 0.45);
    let slide = smooth((p - 0.2) / 0.8);
    let top = window.top + (icon.top - window.top) * slide;
    let bottom = window.bottom + (icon.top - window.bottom) * pinch;
    let y = |edge: usize| top + (bottom - top) * edge as f32 / count as f32;
    let (upper, lower) = (y(i), y(i + 1));
    // how far into the funnel this height is
    let depth = smooth(((upper + lower) / 2.0 - window.top) / (icon.top - window.top).max(1.0)) * pinch;
    Band {
        left: window.left + (icon.left - window.left) * depth,
        right: window.right + (icon.right - window.right) * depth,
        top: upper,
        bottom: lower,
    }
}

pub struct Genie {
    /// A see-through window over the whole screen that the bands are shown in.
    stage: HWND,
    bands: Vec<isize>,
    source: (i32, i32),
    window: Area,
    icon: Area,
    pub target: HWND,
    /// Seconds since it began.
    age: f32,
    /// Coming out of the icon rather than going in.
    pub out: bool,
}

impl Genie {
    /// A stage for the screen `area`. Click-through, and hidden until something moves.
    pub fn stage(area: RECT) -> windows::core::Result<HWND> {
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_NOREDIRECTIONBITMAP;
        unsafe {
            CreateWindowExW(
                style,
                w!("Dock2Backdrop"),
                w!("Dock2 genie"),
                WS_POPUP,
                area.left,
                area.top,
                area.right - area.left,
                area.bottom - area.top,
                None,
                None,
                None,
                None,
            )
        }
    }

    /// `window` and `icon` are in pixels of the stage. None when Windows has no picture of the window.
    pub fn start(stage: HWND, below: HWND, target: HWND, window: Area, icon: Area, out: bool) -> Option<Genie> {
        let mut bands = Vec::with_capacity(BANDS);
        for _ in 0..BANDS {
            match unsafe { DwmRegisterThumbnail(stage, target) } {
                Ok(thumbnail) => bands.push(thumbnail),
                Err(_) => break,
            }
        }
        let size = bands.first().and_then(|&t| unsafe { DwmQueryThumbnailSourceSize(t).ok() });
        let mut genie = Genie { stage, bands, source: (0, 0), window, icon, target, age: 0.0, out };
        match size {
            Some(size) if genie.bands.len() == BANDS && size.cx > 0 && size.cy >= BANDS as i32 => {
                genie.source = (size.cx, size.cy);
            }
            _ => return None, // dropping it lets go of the thumbnails
        }
        genie.place();
        unsafe {
            _ = SetWindowPos(stage, Some(below), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            _ = ShowWindow(stage, SW_SHOWNA);
        }
        Some(genie)
    }

    fn place(&self) {
        let t = (self.age / SECONDS).clamp(0.0, 1.0);
        let p = if self.out { 1.0 - t } else { t };
        let (width, height) = self.source;
        let row = |edge: usize| (height as i64 * edge as i64 / BANDS as i64) as i32;
        for (i, &thumbnail) in self.bands.iter().enumerate() {
            let band = band(i, BANDS, p, self.window, self.icon);
            // rounding both edges from the same numbers leaves no seam between neighbours
            let to = RECT {
                left: band.left.round() as i32,
                top: band.top.round() as i32,
                right: band.right.round() as i32,
                bottom: band.bottom.round() as i32,
            };
            let properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                rcDestination: to,
                rcSource: RECT { left: 0, top: row(i), right: width, bottom: row(i + 1) },
                // the last bit fades into the icon
                opacity: (255.0 * (1.0 - smooth((p - 0.85) / 0.15))) as u8,
                fVisible: (to.bottom > to.top && to.right > to.left).into(),
                ..Default::default()
            };
            unsafe { _ = DwmUpdateThumbnailProperties(thumbnail, &properties) };
        }
    }

    /// Moves on by `dt` seconds. True when it has arrived.
    pub fn step(&mut self, dt: f32) -> bool {
        self.age += dt;
        self.place();
        self.age >= SECONDS
    }
}

impl Drop for Genie {
    fn drop(&mut self) {
        unsafe {
            _ = ShowWindow(self.stage, SW_HIDE);
            for &thumbnail in &self.bands {
                _ = DwmUnregisterThumbnail(thumbnail);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Area = Area { left: 100.0, top: 50.0, right: 1100.0, bottom: 850.0 };
    const ICON: Area = Area { left: 900.0, top: 1000.0, right: 950.0, bottom: 1050.0 };

    #[test]
    fn it_starts_as_the_window_and_ends_inside_the_icon() {
        let all = |p: f32| (0..100).map(move |i| band(i, 100, p, WINDOW, ICON));
        for (i, b) in all(0.0).enumerate() {
            assert_eq!((b.left, b.right, b.top, b.bottom), (100.0, 1100.0, 50.0 + i as f32 * 8.0, 58.0 + i as f32 * 8.0));
        }
        assert!(all(1.0).all(|b| b.left == 900.0 && b.right == 950.0 && b.top == 1000.0 && b.bottom == 1000.0));
    }

    #[test]
    fn the_bands_never_tear_apart_or_turn_inside_out() {
        // also a maximised window, which reaches below the top of the icon
        let maximised = Area { left: 0.0, top: 0.0, right: 2560.0, bottom: 1440.0 };
        for window in [WINDOW, maximised] {
            for step in 0..=100 {
                let p = step as f32 / 100.0;
                for i in 0..99 {
                    let (a, b) = (band(i, 100, p, window, ICON), band(i + 1, 100, p, window, ICON));
                    assert_eq!(a.bottom, b.top, "gap at {p}");
                    assert!(a.right > a.left && a.bottom >= a.top - 0.001, "inside out at {p}");
                }
            }
        }
    }
}
