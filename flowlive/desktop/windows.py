"""Windows 10/11. Capture a client area and send bounded, foreground-only input."""

from __future__ import annotations

import asyncio
import ctypes as c
import os
from ctypes import wintypes as w

from PIL import Image, ImageDraw, ImageGrab

from .protocol import DesktopError, Frame, Suggestion, TransientCapture, Window


# The union is sized by MOUSEINPUT on both 32- and 64-bit Windows.
class Mouse(c.Structure):
    _fields_ = [
        ("x", c.c_int32),
        ("y", c.c_int32),
        ("data", c.c_uint32),
        ("flags", c.c_uint32),
        ("time", c.c_uint32),
        ("extra", c.c_size_t),
    ]


class Key(c.Structure):
    _fields_ = [
        ("vk", c.c_uint16),
        ("scan", c.c_uint16),
        ("flags", c.c_uint32),
        ("time", c.c_uint32),
        ("extra", c.c_size_t),
    ]


class Packet(c.Union):
    _fields_ = [("mouse", Mouse), ("key", Key)]


class Input(c.Structure):
    _fields_ = [("kind", c.c_uint32), ("packet", Packet)]


def packets(action: Suggestion):
    def mouse(flag, data=0):
        return Input(0, Packet(mouse=Mouse(0, 0, data, flag, 0, 0)))

    if action.kind in ("scroll_up", "scroll_down"):
        return [mouse(0x0800, 360 if action.kind == "scroll_up" else -360)]
    if action.kind not in ("click", "double_click", "type"):
        raise DesktopError("不支持的操作。")
    events = [mouse(0x0002), mouse(0x0004)]  # left down, left up
    if action.kind == "double_click":
        events *= 2
    if action.kind == "type":
        # KEYEVENTF_UNICODE uses UTF-16 code units. No clipboard, shortcut or return key.
        buf = action.text.encode("utf-16-le")
        for i in range(0, len(buf), 2):
            scan = int.from_bytes(buf[i : i + 2], "little")
            events.extend(Input(1, Packet(key=Key(0, scan, flags, 0, 0))) for flags in (4, 6))
    return events


def bind(dll, name, returns, *args):
    func = getattr(dll, name)
    func.argtypes = args
    func.restype = returns
    return func


class Windows:
    controller: int | None = None
    overlay: int | None = None

    def __init__(self):
        self.u = u = c.WinDLL("user32", use_last_error=True)
        self.g = g = c.WinDLL("gdi32", use_last_error=True)
        # Call before constructing the Qt application. Keep all origins in physical pixels.
        if hasattr(u, "SetProcessDpiAwarenessContext"):
            bind(u, "SetProcessDpiAwarenessContext", w.BOOL, c.c_void_p)(-4)
        self.callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
        bind(u, "EnumWindows", w.BOOL, self.callback, w.LPARAM)
        for name in ("IsWindowVisible", "IsIconic", "IsHungAppWindow", "SetForegroundWindow"):
            bind(u, name, w.BOOL, w.HWND)
        bind(u, "GetWindowTextW", c.c_int, w.HWND, w.LPWSTR, c.c_int)
        bind(u, "GetWindowThreadProcessId", w.DWORD, w.HWND, c.POINTER(w.DWORD))
        bind(u, "GetClientRect", w.BOOL, w.HWND, c.POINTER(w.RECT))
        bind(u, "GetWindowRect", w.BOOL, w.HWND, c.POINTER(w.RECT))
        bind(u, "ClientToScreen", w.BOOL, w.HWND, c.POINTER(w.POINT))
        bind(u, "GetForegroundWindow", w.HWND)
        bind(u, "WindowFromPoint", w.HWND, w.POINT)
        bind(u, "GetAncestor", w.HWND, w.HWND, w.UINT)
        bind(u, "GetWindow", w.HWND, w.HWND, w.UINT)
        bind(u, "GetAsyncKeyState", w.SHORT, c.c_int)
        bind(u, "SetCursorPos", w.BOOL, c.c_int, c.c_int)
        bind(u, "GetCursorPos", w.BOOL, c.POINTER(w.POINT))
        bind(u, "SendInput", w.UINT, w.UINT, c.POINTER(Input), c.c_int)
        bind(u, "PrintWindow", w.BOOL, w.HWND, w.HDC, w.UINT)
        bind(g, "CreateCompatibleDC", w.HDC, w.HDC)
        bind(
            g,
            "CreateDIBSection",
            w.HBITMAP,
            w.HDC,
            c.c_void_p,
            w.UINT,
            c.POINTER(c.c_void_p),
            w.HANDLE,
            w.DWORD,
        )
        bind(g, "SelectObject", w.HANDLE, w.HDC, w.HANDLE)
        bind(g, "DeleteObject", w.BOOL, w.HANDLE)
        bind(g, "DeleteDC", w.BOOL, w.HDC)
        bind(g, "GdiFlush", w.BOOL)
        self._capturing = asyncio.Lock()

    def _identify(self, hwnd):
        u = self.u
        pid = w.DWORD()
        if not hwnd or not u.IsWindowVisible(hwnd) or u.IsIconic(hwnd):
            return None
        if not u.GetWindowThreadProcessId(hwnd, c.byref(pid)) or pid.value == os.getpid():
            return None
        title = c.create_unicode_buffer(512)
        if not u.GetWindowTextW(hwnd, title, len(title)) or not title.value.strip():
            return None
        return Window(hwnd, pid.value, title.value.strip())

    def windows(self):
        choices = []

        @self.callback
        def visit(hwnd, _):
            item = self._identify(hwnd)
            if item:
                choices.append(item)
            return True

        self.u.EnumWindows(visit, 0)
        return choices + [Window(0, 0, "整个主屏幕 · 包含通知和其他窗口", readonly=True)]

    def _geometry(self, target):
        hwnd = target.handle
        current = self._identify(hwnd)
        if not current:
            pid = w.DWORD()
            if self.u.GetWindowThreadProcessId(hwnd, c.byref(pid)) and pid.value == target.pid:
                raise TransientCapture("窗口暂不可见。")
        if not current or current.pid != target.pid or self.u.IsHungAppWindow(hwnd):
            raise DesktopError("目标已关闭、替换或无响应，已停止采集。")
        rect = w.RECT()
        p = w.POINT()
        if not self.u.GetClientRect(hwnd, c.byref(rect)) or not self.u.ClientToScreen(hwnd, c.byref(p)):
            raise DesktopError("无法读取窗口尺寸。")
        if min(rect.right, rect.bottom) < 8 or rect.right * rect.bottom > 20_000_000:
            raise DesktopError("请调整窗口大小后再试。")
        return current, (p.x, p.y), (rect.right, rect.bottom)

    def dialog(self, target):
        item = self._identify(self.u.GetForegroundWindow())
        if (
            item
            and item.pid == target.pid
            and item.handle != target.handle
            and self.u.GetWindow(item.handle, 4) == target.handle
        ):  # GW_OWNER
            return item
        return None

    def _panel_rects(self):
        rects = []
        for hwnd in (self.controller, self.overlay):
            if not hwnd or self.u.IsIconic(hwnd) or not self.u.IsWindowVisible(hwnd):
                continue
            rect = w.RECT()
            if not self.u.GetWindowRect(hwnd, c.byref(rect)):
                raise DesktopError("无法遮盖助手面板，已停止整屏采集。")
            rects.append((rect.left, rect.top, rect.right, rect.bottom))
        return rects

    def _grab(self, target):
        if not self.u.GetForegroundWindow():
            raise TransientCapture("当前没有可用的交互桌面。")
        if target.readonly:
            before = self._panel_rects()
            image = ImageGrab.grab().convert("RGB")
            # Avoid feeding the preview and status text back into the vision model.
            for rect in before + self._panel_rects():
                ImageDraw.Draw(image).rectangle(rect, fill="#14272e")
            return Frame(target, (0, 0), image)
        current, origin, size = self._geometry(target)
        width, height = size
        # Top-down, uncompressed 32-bit DIB. Never fall back to the whole screen.
        h = (c.c_int32 * 10)(40, width, -height, 1 | (32 << 16))
        bits = c.c_void_p()
        dc = self.g.CreateCompatibleDC(None)
        if not dc:
            raise DesktopError("无法初始化截图。")
        bitmap = old = None
        try:
            bitmap = self.g.CreateDIBSection(dc, c.byref(h), 0, c.byref(bits), None, 0)
            if not bitmap or not bits:
                raise DesktopError("无法创建截图缓冲区。")
            old = self.g.SelectObject(dc, bitmap)
            # PW_CLIENTONLY | PW_RENDERFULLCONTENT, even if our controller covers the app.
            if not old or not self.u.PrintWindow(target.handle, dc, 3):
                raise DesktopError("此窗口不允许捕获，请选择其他窗口。")
            self.g.GdiFlush()
            image = Image.frombytes("RGB", size, c.string_at(bits, width * height * 4), "raw", "BGRX")
        finally:
            if old:
                self.g.SelectObject(dc, old)
            if bitmap:
                self.g.DeleteObject(bitmap)
            self.g.DeleteDC(dc)
        if self._geometry(target) != (current, origin, size):
            raise TransientCapture("采集时窗口发生变化，等待新画面。")
        return Frame(current, origin, image)

    async def capture(self, window):
        # PrintWindow calls into the application; never block the stop button on it.
        async with self._capturing:
            return await asyncio.to_thread(self._grab, window)

    def stopped(self):
        return bool(self.u.GetAsyncKeyState(0x77) & 0x8000)  # F8

    def focused(self, window):
        return self.u.GetForegroundWindow() == window.handle

    def activate(self, window):
        if window.readonly or not self._identify(window.handle):
            raise DesktopError("此目标不可操作。")
        if self.u.GetForegroundWindow() != window.handle and not self.u.SetForegroundWindow(window.handle):
            raise DesktopError("无法激活窗口。请检查遮挡或权限。")

    def _check_focus(self, frame, p):
        hwnd = frame.window.handle
        u = self.u
        if frame.window.readonly or self._geometry(frame.window) != (
            frame.window,
            frame.origin,
            frame.image.size,
        ):
            raise DesktopError("窗口已移动。")
        if u.GetForegroundWindow() != hwnd or u.GetAncestor(u.WindowFromPoint(p), 2) != hwnd:
            raise DesktopError("目标失去焦点或被遮挡，未发送输入。")
        if any(u.GetAsyncKeyState(k) & 0x8000 for k in (1, 2, 4, 16, 17, 18, 91, 92, 0x77)):
            raise DesktopError("检测到停止键、鼠标按键或组合键，已取消。")

    async def dispatch(self, frame, action):
        events = packets(action)
        dx, dy = frame.pixel(action)
        p = w.POINT(frame.origin[0] + dx, frame.origin[1] + dy)
        self._check_focus(frame, p)
        actual = w.POINT()
        if (
            not self.u.SetCursorPos(p.x, p.y)
            or not self.u.GetCursorPos(c.byref(actual))
            or (actual.x, actual.y) != (p.x, p.y)
        ):
            raise DesktopError("无法定位鼠标。")
        self._check_focus(frame, p)
        if action.kind == "type":
            self._send(events[:2])
            await asyncio.sleep(0.13)
            self._check_focus(frame, p)
            self._send(events[2:])
        else:
            self._send(events)

    def _send(self, events):
        buf = (Input * len(events))(*events)
        if self.u.SendInput(len(buf), buf, c.sizeof(Input)) != len(buf):
            raise DesktopError("系统仅接受部分输入或拒绝操作，请检查窗口。不会自动重试。")
