"""Optional headless UI smoke. No OS input or API key is required."""

import asyncio

import pytest
from PIL import Image

from flowlive.desktop.protocol import Frame, Window
from flowlive.desktop.session import Desktop


def test_preview_and_confirmation(monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.delenv("FLOWLIVE_DESKTOP_KEY", raising=False)
    pytest.importorskip("PySide6")
    from PySide6.QtCore import Qt
    from PySide6.QtTest import QTest
    from PySide6.QtWidgets import QApplication

    from flowlive.desktop.view import Panel

    class Simulator:
        actions = []

        def windows(self):
            return [Window(2, 3, "便签"), Window(0, 0, "主屏幕", True)]

        def stopped(self):
            return False

        async def capture(self, target):
            return Frame(target, (40, 20), Image.new("RGB", (800, 480), "#e4f5f0"))

        def activate(self, target):
            assert target.handle == 2

        async def dispatch(self, frame, action):
            self.actions.append(frame.pixel(action))

    app = QApplication.instance() or QApplication([])
    loop = asyncio.new_event_loop()
    d = Desktop(Simulator())
    p = Panel(d, loop)
    try:
        p.show()
        p.start.click()
        p.pump()
        app.processEvents()
        assert d.latest
        p.preview.repaint()
        QTest.mouseClick(p.preview, Qt.MouseButton.LeftButton, pos=p.preview.rect().center())
        assert p.approve.isEnabled() and d.pending and not d.surface.actions
        p.approve.click()
        for _ in range(60):
            QTest.qWait(10)
            if d.surface.actions:
                break
        assert len(d.surface.actions) == 1
        x, y = d.surface.actions[0]
        assert abs(x - 400) < 5 and abs(y - 240) < 5
        p.halt.click()
        assert not d.target and not p.preview.pixmap
        p.select.setCurrentIndex(1)
        p.start.click()
        p.pump()
        assert not p.auto.isEnabled()
        assert not p.act_btn.isEnabled()
        p.stop()
    finally:
        p.close()
        p.deleteLater()
        from PySide6.QtCore import QEvent

        app.sendPostedEvents(None, QEvent.Type.DeferredDelete)
        tasks = asyncio.all_tasks(loop)
        for t in tasks:
            t.cancel()
        if tasks:
            loop.run_until_complete(asyncio.gather(*tasks, return_exceptions=True))
        loop.close()


def test_floating_bar_keeps_timer_alive_and_f8_stops(monkeypatch):
    monkeypatch.setenv("QT_QPA_PLATFORM", "offscreen")
    monkeypatch.delenv("FLOWLIVE_DESKTOP_KEY", raising=False)
    pytest.importorskip("PySide6")
    from PySide6.QtCore import Qt
    from PySide6.QtWidgets import QApplication

    from flowlive.desktop.protocol import Observation
    from flowlive.desktop.view import Panel

    class Surface:
        halt = False

        def stopped(self):
            return self.halt

        def windows(self):
            return [Window(1, 2, "表单")]

        async def capture(self, w):
            return Frame(w, (0, 0), Image.new("RGB", (720, 540)))

        async def watch(self, frame, goal):
            return Observation(summary="未填写")

    app = QApplication.instance() or QApplication([])
    loop = asyncio.new_event_loop()
    desk = Desktop(Surface())
    desk.model = desk.surface
    p = Panel(desk, loop)
    try:
        p.show()
        p.start.click()
        p.pump()
        p.watch_btn.click()
        p.pump()
        p.pump()
        p.fold.click()
        app.processEvents()
        assert p.bar.isVisible() and not p.isVisible()
        assert p.bar.windowFlags() & Qt.WindowType.WindowDoesNotAcceptFocus
        assert p.bar.testAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        assert desk.watching and p.bar.watch.isChecked()
        n = desk.count
        assert p.sampler.isActive()
        p.sampler.timeout.emit()
        p.pump()
        assert desk.count > n and desk.watch_message == "未填写"
        p.goal.setText("点击姓名")
        p.revise()
        p.bar.expand.click()
        assert desk.watching and p.isVisible()
        p.fold.click()
        desk.surface.halt = True
        p.pump()
        assert not desk.watching and not desk.target and not p.bar.isVisible()
        assert p.isVisible()
    finally:
        p.close()
        p.deleteLater()
        from PySide6.QtCore import QEvent

        app.sendPostedEvents(None, QEvent.Type.DeferredDelete)
        tasks = asyncio.all_tasks(loop)
        for t in tasks:
            t.cancel()
        if tasks:
            loop.run_until_complete(asyncio.gather(*tasks, return_exceptions=True))
        loop.close()
