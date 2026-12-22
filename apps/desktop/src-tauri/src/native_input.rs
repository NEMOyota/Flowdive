//! The only Win32 input sink. No webview command accepts a key or coordinates.
use flow_core::{
    Scope,
    automation::{Kind, Point, Result, Step, absolute, combo},
    guard::Surface,
};
use std::{
    cell::Cell,
    hash::BuildHasher,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering::*},
    },
};
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{LibraryLoader::GetModuleHandleW, Threading::*},
    UI::{
        HiDpi::*,
        Input::{KeyboardAndMouse::*, *},
        WindowsAndMessaging::*,
    },
};

static SERIAL: AtomicU64 = AtomicU64::new(1);
static REVIEW: AtomicBool = AtomicBool::new(false);
pub fn serial() -> u64 {
    SERIAL.load(Acquire)
}
pub fn cancel() {
    SERIAL.fetch_add(1, AcqRel);
}
pub fn reviewing(b: bool) {
    PHYSICAL_DOWN.store(false, Release);
    REVIEW.store(b, Release)
}
static PHYSICAL_DOWN: AtomicBool = AtomicBool::new(false);
pub fn take_physical_down() -> bool {
    PHYSICAL_DOWN.swap(false, AcqRel)
}
fn tag() -> usize {
    static ID: OnceLock<usize> = OnceLock::new();
    *ID.get_or_init(|| {
        std::collections::hash_map::RandomState::new().hash_one(std::process::id()) as usize | 1
    })
}
thread_local! {
 static HOOKS:Cell<Option<[HHOOK;2]>>=const{Cell::new(None)};
 static POS:Cell<Option<(i32,i32)>>=const{Cell::new(None)};
 static DELTA:Cell<(i32,i32)>=const{Cell::new((0,0))};
}
fn motion() {
    // During an unarmed review the user must be able to reach the confirmation.
    if !REVIEW.load(Acquire) {
        cancel()
    }
}
unsafe extern "system" fn mouse(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if n == HC_ACTION as i32 {
            let e = &*(l.0 as *const MSLLHOOKSTRUCT);
            let own = e.flags & LLMHF_INJECTED != 0 && e.dwExtraInfo == tag();
            let pt = (e.pt.x, e.pt.y);
            if own {
                POS.set(Some(pt))
            } else if w.0 == WM_MOUSEMOVE as usize {
                if POS
                    .get()
                    .is_none_or(|p| p.0.abs_diff(pt.0) > 2 || p.1.abs_diff(pt.1) > 2)
                {
                    POS.set(Some(pt));
                    motion()
                }
            } else if !matches!(
                w.0 as u32,
                WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP
            ) {
                let consent = w.0 as u32 == WM_LBUTTONDOWN
                    && e.flags & LLMHF_INJECTED == 0
                    && REVIEW.load(Acquire)
                    && crate::bar::in_review(e.pt);
                PHYSICAL_DOWN.store(consent, Release);
                if !consent {
                    cancel()
                }
            }
        }
        CallNextHookEx(None, n, w, l)
    }
}
unsafe extern "system" fn keyboard(n: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if n == HC_ACTION as i32 && matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
            let e = &*(l.0 as *const KBDLLHOOKSTRUCT);
            if !e.flags.contains(LLKHF_INJECTED) || e.dwExtraInfo != tag() {
                cancel()
            }
        }
        CallNextHookEx(None, n, w, l)
    }
}
pub fn install() -> windows::core::Result<()> {
    unsafe {
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let a = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), Some(module), 0)?;
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(module), 0) {
            Ok(b) => {
                HOOKS.set(Some([a, b]));
                let mut pt = POINT::default();
                GetCursorPos(&mut pt).ok();
                POS.set(Some((pt.x, pt.y)));
                Ok(())
            }
            Err(e) => {
                let _ = UnhookWindowsHookEx(a);
                Err(e)
            }
        }
    }
}
pub fn unregister() {
    if let Some(pair) = HOOKS.take() {
        for hook in pair {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
    }
}
pub fn raw(l: LPARAM) {
    unsafe {
        let mut r = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        if GetRawInputData(
            HRAWINPUT(l.0 as _),
            RID_INPUT,
            Some((&mut r as *mut RAWINPUT).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        ) == u32::MAX
        {
            cancel();
            return;
        }
        if r.header.dwType == RIM_TYPEKEYBOARD.0 {
            let k = r.data.keyboard;
            if k.ExtraInformation != tag() as u32 && matches!(k.Message, WM_KEYDOWN | WM_SYSKEYDOWN)
            {
                cancel()
            }
        } else if r.header.dwType == RIM_TYPEMOUSE.0 {
            let m = r.data.mouse;
            if m.ulExtraInformation == tag() as u32 {
                return;
            }
            let buttons = m.Anonymous.Anonymous.usButtonFlags;
            if buttons & 0x0d55 != 0 {
                let mut p = POINT::default();
                if buttons != 1
                    || !REVIEW.load(Acquire)
                    || GetCursorPos(&mut p).is_err()
                    || !crate::bar::in_review(p)
                {
                    cancel()
                }
            }
            let (dx, dy) = DELTA.get();
            let x = dx.saturating_add(m.lLastX);
            let y = dy.saturating_add(m.lLastY);
            if x.unsigned_abs() > 2 || y.unsigned_abs() > 2 {
                motion();
                DELTA.set((0, 0))
            } else {
                DELTA.set((x, y))
            }
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geometry {
    pub surface: Surface,
    window: RECT,
    client: RECT,
    focus: isize,
}
fn fits(rect: RECT, w: u32, h: u32) -> bool {
    rect.right - rect.left == w as i32 && rect.bottom - rect.top == h as i32
}
pub fn geometry(scope: Scope, width: u32, height: u32) -> Option<Geometry> {
    unsafe {
        let h = GetForegroundWindow();
        let mut pid = 0;
        let tid = GetWindowThreadProcessId(h, Some(&mut pid));
        if tid == 0 || pid == std::process::id() || IsIconic(h).as_bool() {
            return None;
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(tid, &mut gui).ok()?;
        let focus = gui.hwndFocus.0 as isize;
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut t, mut e, mut k, mut u) = Default::default();
        let times = GetProcessTimes(proc, &mut t, &mut e, &mut k, &mut u);
        let _ = CloseHandle(proc);
        times.ok()?;
        let process_start = ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        let mut window = RECT::default();
        GetWindowRect(h, &mut window).ok()?;
        let mut client = RECT::default();
        GetClientRect(h, &mut client).ok()?;
        let mut origin = POINT::default();
        ClientToScreen(h, &mut origin).ok().ok()?;
        client.left = origin.x;
        client.top = origin.y;
        client.right += origin.x;
        client.bottom += origin.y;
        let bounds = match scope {
            Scope::Monitor(n) => {
                let m = if n == 0 {
                    MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
                } else {
                    HMONITOR(n as _)
                };
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                GetMonitorInfoW(m, &mut info).ok().ok()?;
                info.rcMonitor
            }
            Scope::Window { hwnd, pid: p } => {
                if hwnd != h.0 as isize || p != pid {
                    return None;
                }
                let mut ext = RECT::default();
                let dwm = DwmGetWindowAttribute(
                    h,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut ext as *mut RECT).cast(),
                    size_of::<RECT>() as u32,
                );
                if dwm.is_ok() && fits(ext, width, height) {
                    ext
                } else if fits(window, width, height) {
                    window
                } else {
                    client
                }
            }
        };
        let dpi = GetDpiForWindow(h);
        if dpi == 0 || !fits(bounds, width, height) {
            return None;
        }
        Some(Geometry {
            surface: Surface {
                scope,
                left: bounds.left,
                top: bounds.top,
                width,
                height,
                dpi,
                foreground: h.0 as isize,
                pid,
                process_start,
                roi: 0,
            },
            client,
            window,
            focus,
        })
    }
}
fn class(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}
pub type Pixel = (i32, i32);
pub const CHANGED: &str = "目标前景、焦点、几何或遮挡发生变化，已停止";
fn elevated(pid: u32) -> Option<bool> {
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened.ok()?;
        let mut info = TOKEN_ELEVATION::default();
        let mut len = 0;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut info as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        result.ok()?;
        Some(info.TokenIsElevated != 0)
    }
}
impl Geometry {
    pub fn current(self) -> bool {
        let s = self.surface;
        geometry(s.scope, s.width, s.height) == Some(self)
    }
    pub fn pixel(self, p: Point) -> Result<Pixel> {
        self.surface.map(p[0], p[1]).ok_or(CHANGED)
    }
    fn hit(self, (x, y): Pixel) -> Result<HWND> {
        unsafe {
            let pt = POINT { x, y };
            let h = WindowFromPoint(pt);
            if h.is_invalid()
                || GetAncestor(h, GA_ROOT).0 as isize != self.surface.foreground
                || (matches!(self.surface.scope, Scope::Window { .. })
                    && !PtInRect(&self.client, pt).as_bool())
            {
                return Err(CHANGED);
            }
            Ok(h)
        }
    }
    pub fn inspect(self, step: &Step, p: Point) -> Result<(String, bool)> {
        if !self.current() {
            return Err(CHANGED);
        }
        if elevated(self.surface.pid) != Some(false) {
            return Err("管理员窗口或权限无法核实 · UIPI 保护，需手动操作");
        }
        let hit = self.hit(self.pixel(p)?)?;
        let window = HWND(self.surface.foreground as _);
        let mut buf = [0u16; 256];
        let n = unsafe { GetWindowTextW(window, &mut buf) };
        let context = format!(
            "{} {} {}",
            class(window),
            String::from_utf16_lossy(&buf[..n.max(0) as usize]),
            class(hit)
        );
        let keyboard = matches!(step.kind, Kind::Type | Kind::Hotkey);
        if keyboard
            && (self.focus == 0
                || (hit.0 as isize != self.focus
                    && !unsafe { IsChild(HWND(self.focus as _), hit) }.as_bool()))
        {
            return Err("输入框未聚焦，请先手动点入");
        }
        let edit = class(hit).eq_ignore_ascii_case("Edit");
        if edit && unsafe { GetWindowLongW(hit, GWL_STYLE) } & ES_PASSWORD != 0 {
            return Err("密码框请手动操作");
        }
        Ok((context, edit))
    }
}
fn key(vk: u16, unicode: bool, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP
    }
    if unicode {
        flags |= KEYEVENTF_UNICODE
    } else if matches!(vk, 35..=40 | 46) {
        flags |= KEYEVENTF_EXTENDEDKEY
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(if unicode { 0 } else { vk }),
                wScan: if unicode { vk } else { 0 },
                dwFlags: flags,
                dwExtraInfo: tag(),
                ..Default::default()
            },
        },
    }
}
fn button(f: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: f,
                mouseData: data as u32,
                dwExtraInfo: tag(),
                ..Default::default()
            },
        },
    }
}
fn movement((x, y): Pixel) -> Result<INPUT> {
    unsafe {
        let dx = absolute(
            x,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
        )
        .ok_or(CHANGED)?;
        let dy = absolute(
            y,
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
        .ok_or(CHANGED)?;
        Ok(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    dwExtraInfo: tag(),
                    ..Default::default()
                },
            },
        })
    }
}
fn send(seq: &[INPUT], release: &[INPUT]) -> Result<()> {
    let n = unsafe { SendInput(seq, size_of::<INPUT>() as i32) } as usize;
    if n != seq.len() {
        if n > 0 && !release.is_empty() {
            unsafe {
                SendInput(release, size_of::<INPUT>() as i32);
            }
        }
        return Err("Windows 拒绝输入或仅部分完成，可能受管理员权限 / UIPI 限制");
    }
    Ok(())
}
pub fn dispatch(
    step: &Step,
    g: Geometry,
    a: Pixel,
    b: Option<Pixel>,
    live: impl Fn() -> bool,
) -> Result<()> {
    let check = || {
        if !live()
            || !g.current()
            || unsafe {
                [16, 17, 18, 91, 92, 119]
                    .iter()
                    .any(|&key| GetAsyncKeyState(key) < 0)
            }
        {
            return Err(CHANGED);
        }
        Ok(())
    };
    check()?;
    g.hit(a)?;
    if unsafe { [1, 2, 4].iter().any(|&key| GetAsyncKeyState(key) < 0) } {
        return Err("用户正在操作");
    }
    use Kind::*;
    match step.kind {
        Type => {
            for ch in step.text.chars() {
                check()?;
                let units = ch.encode_utf16(&mut [0; 2]).to_vec();
                let seq = units
                    .iter()
                    .flat_map(|&k| [key(k, true, false), key(k, true, true)])
                    .collect::<Vec<_>>();
                send(
                    &seq,
                    &units
                        .iter()
                        .map(|&k| key(k, true, true))
                        .collect::<Vec<_>>(),
                )?;
            }
        }
        Hotkey => {
            let keys = combo(&step.combo).ok_or("组合键不可用")?;
            let up = keys
                .iter()
                .rev()
                .map(|&v| key(v, false, true))
                .collect::<Vec<_>>();
            let mut seq = keys
                .iter()
                .map(|&v| key(v, false, false))
                .collect::<Vec<_>>();
            seq.extend_from_slice(&up);
            check()?;
            send(&seq, &up)?
        }
        Move | Click | DoubleClick | RightClick | ScrollUp | ScrollDown | Drag => {
            let target = g.hit(a)?;
            check()?;
            send(&[movement(a)?], &[])?;
            if step.kind == Move {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
            let mut pt = POINT::default();
            unsafe { GetCursorPos(&mut pt) }.map_err(|_| CHANGED)?;
            if (pt.x, pt.y) != a || g.hit(a)? != target {
                return Err(CHANGED);
            }
            check()?;
            if matches!(step.kind, ScrollUp | ScrollDown) {
                return send(
                    &[button(
                        MOUSEEVENTF_WHEEL,
                        if step.kind == ScrollUp { 120 } else { -120 },
                    )],
                    &[],
                );
            }
            let (down, up) = if step.kind == RightClick {
                (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
            } else {
                (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
            };
            let release = button(up, 0);
            if step.kind == Drag {
                let b = b.ok_or(CHANGED)?;
                g.hit(b)?;
                send(&[button(down, 0)], &[])?;
                let result: Result<()> = (|| {
                    for j in 1..=12 {
                        let pos = (a.0 + (b.0 - a.0) * j / 12, a.1 + (b.1 - a.1) * j / 12);
                        check()?;
                        g.hit(pos)?;
                        send(&[movement(pos)?], &[])?;
                        std::thread::sleep(std::time::Duration::from_millis(9));
                    }
                    Ok(())
                })();
                send(&[release], &[])?;
                result?
            } else {
                let pair = [button(down, 0), release];
                send(
                    &pair.repeat(if step.kind == DoubleClick { 2 } else { 1 }),
                    &[release],
                )?
            }
        }
        _ => return Err("无效输入类型"),
    }
    Ok(())
}
