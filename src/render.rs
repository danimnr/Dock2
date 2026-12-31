//! Drawing on the graphics card: Direct2D into a see-through surface that DirectComposition puts on screen.

use std::collections::HashMap;
use windows::Win32::Foundation::{HMODULE, HWND, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY};
use windows::core::{HSTRING, Interface, Result, w};
use windows_numerics::Vector2;

/// Icons are read once at this size and scaled down by the graphics card.
const ICON_PIXELS: i32 = 256;

pub struct Renderer {
    context: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    brush: ID2D1SolidColorBrush,
    label: IDWriteTextFormat,
    symbol: IDWriteTextFormat,
    text: IDWriteFactory,
    icons: HashMap<String, Option<ID2D1Bitmap1>>,
    size: (u32, u32),
    // kept alive: dropping any of these takes the picture off the screen
    _composition: (IDCompositionDevice, IDCompositionTarget, IDCompositionVisual),
}

pub type Color = D2D1_COLOR_F;

pub fn rgba(rgb: u32, a: f32) -> Color {
    let channel = |shift: u32| (rgb >> shift & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: channel(16), g: channel(8), b: channel(0), a }
}

pub fn rect(left: f32, top: f32, width: f32, height: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right: left + width, bottom: top + height }
}

fn device() -> Result<ID3D11Device> {
    let mut failed = None;
    // the software renderer keeps the dock usable over remote desktop or with a broken driver
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let made = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        match made {
            Ok(()) => {
                if let Some(device) = device {
                    return Ok(device);
                }
            }
            Err(e) => failed = Some(e),
        }
    }
    Err(failed.unwrap_or_else(windows::core::Error::empty))
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, scale: f32) -> Result<Renderer> {
        unsafe {
            let d3d = device()?;
            let dxgi: IDXGIDevice = d3d.cast()?;
            let d2d: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = d2d.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = factory.CreateSwapChainForComposition(&d3d, &desc, None)?;
            let composition: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = composition.CreateTargetForHwnd(hwnd, true)?;
            let visual = composition.CreateVisual()?;
            visual.SetContent(&swap)?;
            target.SetRoot(&visual)?;
            composition.Commit()?;

            let text: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |family, size: f32| -> Result<IDWriteTextFormat> {
                let f = text.CreateTextFormat(
                    family,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("es-es"),
                )?;
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(f)
            };
            let label = format(w!("Segoe UI Variable Text"), 13.0 * scale)?;
            let symbol = format(w!("Segoe Fluent Icons"), 26.0 * scale)?;
            let brush = context.CreateSolidColorBrush(&rgba(0, 1.0), None)?;
            let renderer = Renderer {
                context,
                swap,
                brush,
                label,
                symbol,
                text,
                icons: HashMap::new(),
                size: (width, height),
                _composition: (composition, target, visual),
            };
            renderer.aim()?;
            Ok(renderer)
        }
    }

    fn aim(&self) -> Result<()> {
        unsafe {
            let surface: IDXGISurface = self.swap.GetBuffer(0)?;
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bitmap = self.context.CreateBitmapFromDxgiSurface(&surface, Some(&properties))?;
            self.context.SetTarget(&bitmap);
            Ok(())
        }
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn begin(&self) {
        unsafe {
            self.context.BeginDraw();
            self.context.Clear(Some(&rgba(0, 0.0)));
        }
    }

    /// Fails when the graphics device is gone (driver update, sleep); the caller then makes a new renderer.
    pub fn end(&self) -> Result<()> {
        unsafe {
            self.context.EndDraw(None, None)?;
            // waits for the next screen refresh, which paces the animation
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    fn paint(&self, color: Color) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color) };
        &self.brush
    }

    pub fn fill(&self, area: D2D_RECT_F, radius: f32, color: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: area, radiusX: radius, radiusY: radius };
        unsafe { self.context.FillRoundedRectangle(&shape, self.paint(color)) };
    }

    pub fn stroke(&self, area: D2D_RECT_F, radius: f32, width: f32, color: Color) {
        let shape = D2D1_ROUNDED_RECT { rect: area, radiusX: radius, radiusY: radius };
        unsafe { self.context.DrawRoundedRectangle(&shape, self.paint(color), width, None) };
    }

    pub fn dot(&self, x: f32, y: f32, radius: f32, color: Color) {
        let shape = D2D1_ELLIPSE { point: Vector2::new(x, y), radiusX: radius, radiusY: radius };
        unsafe { self.context.FillEllipse(&shape, self.paint(color)) };
    }

    fn write(&self, text: &str, format: &IDWriteTextFormat, area: D2D_RECT_F, color: Color) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.context.DrawText(
                &wide,
                format,
                &area,
                self.paint(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    pub fn label(&self, text: &str, area: D2D_RECT_F, color: Color) {
        self.write(text, &self.label, area, color);
    }

    /// A glyph from Windows' icon font, scaled with the button it sits on.
    pub fn symbol(&self, glyph: &str, area: D2D_RECT_F, scale: f32, color: Color) {
        let middle = Vector2::new((area.left + area.right) / 2.0, (area.top + area.bottom) / 2.0);
        unsafe {
            self.context.SetTransform(&windows_numerics::Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: middle.X * (1.0 - scale),
                M32: middle.Y * (1.0 - scale),
            });
        }
        self.write(glyph, &self.symbol, area, color);
        unsafe { self.context.SetTransform(&windows_numerics::Matrix3x2::identity()) };
    }

    pub fn label_width(&self, text: &str) -> f32 {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(layout) = self.text.CreateTextLayout(&wide, &self.label, 2000.0, 100.0) {
                _ = layout.GetMetrics(&mut metrics);
            }
        }
        metrics.width
    }

    /// The icon of a program, shortcut or Store app, read the first time and kept.
    pub fn icon(&mut self, path: &str, area: D2D_RECT_F) {
        if !self.icons.contains_key(path) {
            let icon = self.load(path).ok();
            self.icons.insert(path.to_string(), icon);
        }
        match &self.icons[path] {
            Some(bitmap) => unsafe {
                self.context.DrawBitmap(bitmap, Some(&area), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None)
            },
            None => self.fill(area, (area.right - area.left) * 0.22, rgba(0x808890, 0.8)),
        }
    }

    fn load(&self, path: &str) -> Result<ID2D1Bitmap1> {
        unsafe {
            let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            let size = SIZE { cx: ICON_PIXELS, cy: ICON_PIXELS };
            let handle = item.GetImage(size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)?;
            let mut about = BITMAP::default();
            GetObjectW(handle.into(), size_of::<BITMAP>() as i32, Some(&mut about as *mut _ as _));
            let (w, h) = (about.bmWidth, about.bmHeight.abs());
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top row first
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            };
            let mut pixels = vec![0u8; (w.max(0) * h * 4) as usize];
            let screen = GetDC(None);
            let rows = GetDIBits(screen, handle, 0, h as u32, Some(pixels.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS);
            ReleaseDC(None, screen);
            _ = DeleteObject(handle.into());
            if rows != h || h == 0 {
                return Err(windows::core::Error::empty());
            }
            premultiply(&mut pixels);
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let size = D2D_SIZE_U { width: w as u32, height: h as u32 };
            self.context.CreateBitmap(size, Some(pixels.as_ptr() as _), w as u32 * 4, &properties)
        }
    }
}

/// The shell hands out some icons with straight alpha and some already premultiplied. Straight ones have
/// at least one colour brighter than its alpha, which premultiplied pixels never do.
fn premultiply(bgra: &mut [u8]) {
    if bgra.chunks_exact(4).all(|p| p[3] == 0) {
        bgra.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        return;
    }
    if bgra.chunks_exact(4).any(|p| p[0].max(p[1]).max(p[2]) > p[3]) {
        for p in bgra.chunks_exact_mut(4) {
            let a = p[3] as u32;
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * a + 127) / 255) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_straight_alpha_is_premultiplied() {
        let mut straight = [200, 100, 50, 128];
        premultiply(&mut straight);
        assert_eq!(straight, [100, 50, 25, 128]);
        let mut done = [100, 50, 25, 128];
        premultiply(&mut done);
        assert_eq!(done, [100, 50, 25, 128]);
    }
}
