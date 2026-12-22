// WGC owns its D3D context on a dedicated MTA thread. No GDI/whole-screen fallback.
use crate::shell::App;
use flow_core::{Scope, Stamp};
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tokio::sync::watch;
use windows::{
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::*,
        Graphics::{Direct3D::*, Direct3D11::*, Dxgi::*, Gdi::*},
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop, *},
        UI::WindowsAndMessaging::*,
    },
    core::{self, Interface},
};
#[derive(Clone)]
pub struct Frame {
    pub jpeg: Arc<Vec<u8>>,
    pub at: Stamp,
    pub key: Vec<u8>,
    pub revision: u64,
    pub geo: Option<crate::native_input::Geometry>,
    pub rgb: Arc<Vec<u8>>,
    pub dims: (usize, usize),
}
#[derive(serde::Serialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    #[serde(skip)]
    pub scope: Scope,
}
pub fn choices() -> Vec<Choice> {
    let mut v = vec![Choice {
        id: "primary".into(),
        label: "整个桌面 · 主显示器".into(),
        scope: Scope::default(),
    }];
    unsafe extern "system" fn monitor(
        h: HMONITOR,
        _: HDC,
        r: *mut RECT,
        data: LPARAM,
    ) -> windows::core::BOOL {
        unsafe {
            let list = &mut *(data.0 as *mut Vec<Choice>);
            let rect = *r;
            if h != MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) {
                list.push(Choice {
                    id: format!("m{}", h.0 as isize),
                    label: format!(
                        "显示器 {} · {} × {}",
                        list.len() + 1,
                        rect.right - rect.left,
                        rect.bottom - rect.top
                    ),
                    scope: Scope::Monitor(h.0 as isize),
                });
            }
            true.into()
        }
    }
    unsafe extern "system" fn window(h: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != 0
                && pid != std::process::id()
                && IsWindowVisible(h).as_bool()
                && !IsIconic(h).as_bool()
            {
                let mut name = [0u16; 160];
                let n = GetWindowTextW(h, &mut name);
                if n > 0 {
                    let list = &mut *(data.0 as *mut Vec<Choice>);
                    let hwnd = h.0 as isize;
                    list.push(Choice {
                        id: format!("w{hwnd}-{pid}"),
                        label: String::from_utf16_lossy(&name[..n as usize]),
                        scope: Scope::Window { hwnd, pid },
                    });
                }
            }
            true.into()
        }
    }
    unsafe {
        let param = LPARAM(&mut v as *mut _ as isize);
        let _ = EnumDisplayMonitors(None, None, Some(monitor), param);
        let _ = EnumWindows(Some(window), param);
    }
    v
}
fn valid_window(hwnd: isize, pid: u32) -> bool {
    unsafe {
        let mut found = 0;
        let h = HWND(hwnd as _);
        GetWindowThreadProcessId(h, Some(&mut found));
        found == pid && found != 0 && found != std::process::id() && IsWindowVisible(h).as_bool()
    }
}
pub fn start(
    scope: Scope,
    session: u64,
    app: Weak<App>,
    tx: watch::Sender<Option<Frame>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || unsafe {
        if RoInitialize(RO_INIT_MULTITHREADED).is_err() {
            if let Some(a) = app.upgrade() {
                a.capture_failed(session)
            }
            return;
        }
        let result = capture(scope, session, &app, &tx);
        RoUninitialize();
        if result.is_err()
            && let Some(a) = app.upgrade()
        {
            a.capture_failed(session)
        }
    })
}
const FMT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
fn capture(
    scope: Scope,
    session: u64,
    app: &Weak<App>,
    tx: &watch::Sender<Option<Frame>>,
) -> core::Result<()> {
    unsafe {
        let factory: IGraphicsCaptureItemInterop = core::factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = match scope {
            Scope::Monitor(n) => factory.CreateForMonitor(if n == 0 {
                MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
            } else {
                HMONITOR(n as _)
            })?,
            Scope::Window { hwnd, pid } if valid_window(hwnd, pid) => {
                factory.CreateForWindow(HWND(hwnd as _))?
            }
            _ => return Err(E_INVALIDARG.into()),
        };
        let (mut device, mut ctx) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut ctx),
        )?;
        let dev = device.ok_or(E_FAIL)?;
        let ctx = ctx.ok_or(E_FAIL)?;
        let interop: IDirect3DDevice =
            CreateDirect3D11DeviceFromDXGIDevice(&dev.cast::<IDXGIDevice>()?)?.cast()?;
        let mut size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&interop, FMT, 2, size)?;
        let stream = pool.CreateCaptureSession(&item)?;
        let _ = stream.SetIsCursorCaptureEnabled(false);
        let gone = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = gone.clone();
        let token = item.Closed(&windows::Foundation::TypedEventHandler::new(move |_, _| {
            flag.store(true, std::sync::atomic::Ordering::Release);
            Ok(())
        }))?;
        let mut staging: Option<ID3D11Texture2D> = None;
        let mut next = Instant::now();
        let mut revision = 0;
        let mut previous = None;
        let live = || app.upgrade().is_some_and(|a| a.active(session));
        if live() {
            stream.StartCapture()?
        }
        while !tx.is_closed() && live() {
            std::thread::sleep(Duration::from_millis(48));
            if gone.load(std::sync::atomic::Ordering::Acquire) {
                return Err(E_FAIL.into());
            }
            if let Scope::Window { hwnd, pid } = scope {
                if !valid_window(hwnd, pid) {
                    return Err(E_FAIL.into());
                }
                if IsIconic(HWND(hwnd as _)).as_bool() {
                    revision += 1;
                    tx.send_replace(None);
                    continue;
                }
            }
            let frame = match pool.TryGetNextFrame() {
                Ok(f) => f,
                Err(e) if e.code() == E_POINTER => continue,
                Err(e) => return Err(e),
            };
            let dims = frame.ContentSize()?;
            if dims.Width <= 0 || dims.Height <= 0 {
                frame.Close()?;
                revision += 1;
                tx.send_replace(None);
                continue;
            }
            if dims != size {
                frame.Close()?;
                size = dims;
                pool.Recreate(&interop, FMT, 2, size)?;
                staging = None;
                revision += 1;
                tx.send_replace(None);
                continue;
            }
            if Instant::now() < next {
                frame.Close()?;
                continue;
            }
            next = Instant::now() + Duration::from_millis(220);
            let Some(a) = app.upgrade() else { break };
            let Some(at) = a.frame(session) else { break };
            let geo = crate::native_input::geometry(scope, size.Width as u32, size.Height as u32);
            if geo != previous {
                revision += 1;
                previous = geo;
            }
            // WGC timestamps are QPC-based 100 ns units. A delayed pool frame
            // may predate the command even if it was just dequeued.
            use windows::Win32::System::Performance::{
                QueryPerformanceCounter, QueryPerformanceFrequency,
            };
            let (mut counter, mut hz) = (0, 0);
            QueryPerformanceCounter(&mut counter)?;
            QueryPerformanceFrequency(&mut hz)?;
            let age = (i128::from(counter) * 10_000_000 / i128::from(hz)
                - i128::from(frame.SystemRelativeTime()?.Duration))
                / 10000;
            if !(-10..=450).contains(&age) {
                revision += 1;
                frame.Close()?;
                tx.send_replace(None);
                continue;
            }
            let at = Stamp {
                ms: at.ms.saturating_sub(age.max(0) as u64),
                ..at
            };
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
            let src: ID3D11Texture2D = access.GetInterface()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            src.GetDesc(&mut desc);
            if desc.Width != size.Width as u32 || desc.Height != size.Height as u32 {
                frame.Close()?;
                continue;
            }
            if staging.is_none() {
                desc.Usage = D3D11_USAGE_STAGING;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                dev.CreateTexture2D(&desc, None, Some(&mut staging))?;
            }
            let dst = staging.as_ref().ok_or(E_FAIL)?;
            ctx.CopyResource(dst, &src);
            frame.Close()?;
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(dst, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let (w, h) = (desc.Width as usize, desc.Height as usize);
            let pitch = mapped.RowPitch as usize;
            if mapped.pData.is_null() || pitch < w * 4 {
                ctx.Unmap(dst, 0);
                return Err(E_FAIL.into());
            }
            let bytes =
                std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h - 1) + 4 * w);
            let div = w.max(h).max(960);
            let sw = (w * 960 / div).max(1);
            let sh = (h * 960 / div).max(1);
            let mut rgb = Vec::with_capacity(sw * sh * 3);
            let mut key = Vec::new();
            for y in 0..sh {
                let off = (y * h / sh) * pitch;
                for x in 0..sw {
                    let i = off + 4 * (x * w / sw);
                    let [b, g, r] = [bytes[i], bytes[i + 1], bytes[i + 2]];
                    rgb.extend([r, g, b]);
                    if y % 9 == 0 && x % 9 == 0 {
                        key.push(g >> 3)
                    }
                }
            }
            ctx.Unmap(dst, 0);
            let mut jpeg = Vec::new();
            jpeg_encoder::Encoder::new(&mut jpeg, 82)
                .encode(&rgb, sw as u16, sh as u16, jpeg_encoder::ColorType::Rgb)
                .map_err(|_| E_FAIL)?;
            if live() {
                tx.send_replace(Some(Frame {
                    jpeg: Arc::new(jpeg),
                    at,
                    key,
                    geo,
                    revision,
                    rgb: Arc::new(rgb),
                    dims: (sw, sh),
                }));
            }
        }
        item.RemoveClosed(token)?;
        stream.Close()?;
        pool.Close()?;
        Ok(())
    }
}
