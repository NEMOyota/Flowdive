// Keep the frequently used controls on a native non-activating top-level HWND.
use crate::shell::{App, View};
use flow_core::Mode;
use std::sync::{Arc, OnceLock};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::*,
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::*,
            Input::{KeyboardAndMouse::*, *},
            WindowsAndMessaging::*,
        },
    },
    core::{Result, w},
};
static APP: OnceLock<Arc<App>> = OnceLock::new();
const WIDTH: i32 = 596;
const HEIGHT: i32 = 54;
pub fn dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}
pub fn show_no_activate(handle: isize) {
    unsafe {
        let _ = ShowWindow(HWND(handle as _), SW_SHOWNOACTIVATE);
    }
}
pub fn redraw(h: isize) {
    if h != 0 {
        unsafe {
            let _ = InvalidateRect(Some(HWND(h as _)), None, false);
        }
    }
}
fn layout(h: HWND) -> Result<()> {
    unsafe {
        let dpi = GetDpiForWindow(h) as i32;
        let scale = |v: i32| v * dpi / 96;
        let (w, ht) = (scale(WIDTH), scale(HEIGHT));
        let region = CreateRoundRectRgn(0, 0, w + 1, ht + 1, scale(38), scale(38));
        if SetWindowRgn(h, Some(region), false) == 0 {
            let _ = DeleteObject(region.into());
            return Err(E_FAIL.into());
        }
        SetWindowPos(
            h,
            Some(HWND_TOPMOST),
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2,
            scale(10),
            w,
            ht,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    }
}
pub fn install(app: Arc<App>) -> Result<()> {
    unsafe {
        let _ = APP.set(app.clone());
        let class = w!("FlowdiveTopBar");
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            hInstance: module,
            lpfnWndProc: Some(proc),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_HAND)?,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class,
            w!("Flowdive"),
            WS_POPUP,
            0,
            0,
            WIDTH,
            HEIGHT,
            None,
            None,
            Some(module),
            None,
        )?;
        SetLayeredWindowAttributes(h, COLORREF(0), 243, LWA_ALPHA)?;
        let mut actual = 0;
        let exclude = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).is_ok()
            && GetWindowDisplayAffinity(h, &mut actual).is_ok()
            && actual == WDA_EXCLUDEFROMCAPTURE.0;
        let hotkey = RegisterHotKey(Some(h), 1, MOD_NOREPEAT, VK_F8.0 as u32).is_ok();
        let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: usage,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: h,
        });
        let raw = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32).is_ok();
        {
            let mut i = app.lock();
            i.raw = raw;
            i.hotkey = hotkey;
            i.exclude = exclude;
            i.bar = h.0 as isize;
            if !exclude || !hotkey || !raw {
                i.notice("安全检查失败 · Flow 未启用")
            }
        }
        layout(h)
    }
}
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if let Some(app) = APP.get() {
            match msg {
                WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                WM_ERASEBKGND => return LRESULT(1),
                WM_HOTKEY if w.0 == 1 => {
                    app.stop("F8 · 已急停");
                    return LRESULT(0);
                }
                WM_INPUT => {
                    app.takeover();
                }
                WM_DPICHANGED | WM_DISPLAYCHANGE => {
                    app.takeover();
                    let _ = layout(h);
                }
                WM_LBUTTONUP => {
                    let x = (l.0 & 65535) as i32 * 96 / GetDpiForWindow(h).max(96) as i32;
                    match x {
                        0..=218 => app.panel("history"),
                        219..=296 => app.toggle(),
                        297..=375 => app.panel("sources"),
                        376..=414 => app.audio(true),
                        415..=454 => app.audio(false),
                        455..=496 => app.panel("type"),
                        497..=548 => app.stop("F8 · 已急停"),
                        _ => app.panel("settings"),
                    }
                    return LRESULT(0);
                }
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(h, &mut ps);
                    let _ = paint(h, dc, &app.view());
                    let _ = EndPaint(h, &ps);
                    return LRESULT(0);
                }
                WM_CLOSE => {
                    app.stop("已停止");
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    let _ = UnregisterHotKey(Some(h), 1);
                    app.stop("已停止");
                }
                _ => {}
            }
        }
        DefWindowProcW(h, msg, w, l)
    }
}
fn color(n: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((n >> 16) & 255) as f32 / 255.,
        g: ((n >> 8) & 255) as f32 / 255.,
        b: (n & 255) as f32 / 255.,
        a: 1.,
    }
}
fn rect(x: f32, y: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: r,
        bottom: b,
    }
}
fn round(x: f32, y: f32, r: f32, b: f32, rad: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect(x, y, r, b),
        radiusX: rad,
        radiusY: rad,
    }
}
fn paint(h: HWND, dc: HDC, v: &View) -> Result<()> {
    unsafe {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let dpi = GetDpiForWindow(h) as f32;
        let rt = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        })?;
        let mut bounds = RECT::default();
        GetClientRect(h, &mut bounds)?;
        rt.BindDC(dc, &bounds)?;
        let brush = |hex| rt.CreateSolidColorBrush(&color(hex), None);
        let label = |s: &str,
                     x: f32,
                     right: f32,
                     hex: u32,
                     sz: f32,
                     font: windows::core::PCWSTR,
                     center: bool|
         -> Result<()> {
            let fmt = write.CreateTextFormat(
                font,
                None,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                sz,
                w!("zh-CN"),
            )?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if center {
                fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?
            }
            rt.DrawText(
                &s.encode_utf16().collect::<Vec<_>>(),
                &fmt,
                &rect(x, 0., right, 54.),
                &brush(hex)?,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            Ok(())
        };
        let active = v.mode == Mode::Flow;
        let font = w!("Microsoft YaHei UI");
        let icon = w!("Segoe MDL2 Assets");
        let ink = 0x182832;
        let green = 0x087a63;
        let muted = 0x64737e;
        rt.BeginDraw();
        rt.Clear(Some(&color(0xfbfcfc)));
        rt.DrawRoundedRectangle(
            &round(0.8, 0.8, 595.2, 53.2, 19.),
            &brush(0xd8e1e1)?,
            1.,
            None,
        );
        rt.FillRoundedRectangle(
            &round(15., 22., 25., 32., 5.),
            &brush(if active { 0x06b98a } else { 0x94a4af })?,
        );
        let mut title = v.status.chars().take(12).collect::<String>();
        if title.len() < v.status.len() && v.status.chars().count() > 12 {
            title.push('…')
        }
        label(&title, 35., 215., ink, 13., font, false)?;
        rt.FillRoundedRectangle(
            &round(221., 8., 293., 46., 13.),
            &brush(if active { green } else { ink })?,
        );
        label(
            if active { "■ Flow" } else { "▶ Flow" },
            221.,
            293.,
            0xffffff,
            13.,
            font,
            true,
        )?;
        label(
            if v.scope.starts_with('w') {
                "窗口 ﹀"
            } else {
                "桌面 ﹀"
            },
            297.,
            376.,
            ink,
            13.,
            font,
            true,
        )?;
        for (start, glyph, tint) in [
            (
                376.,
                if v.mic { "\u{e720}" } else { "\u{ec54}" },
                if v.mic { green } else { muted },
            ),
            (
                416.,
                if v.replies { "\u{e767}" } else { "\u{e74f}" },
                if v.replies { green } else { muted },
            ),
            (456., "\u{e765}", ink),
            (549., "\u{e713}", ink),
        ] {
            label(glyph, start, start + 40., tint, 18., icon, true)?;
        }
        rt.FillRoundedRectangle(&round(500., 11., 545., 43., 10.), &brush(0xffe8e6)?);
        label("F8", 500., 545., 0xb52527, 14., font, true)?;
        rt.EndDraw(None, None)
    }
}
