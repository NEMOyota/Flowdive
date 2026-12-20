"""The approval panel lives on the PC. Remote messages cannot press its buttons."""

from __future__ import annotations

import os

from PIL.ImageQt import ImageQt
from PySide6.QtCore import QRect, Qt, QTimer, Signal
from PySide6.QtGui import QColor, QKeySequence, QPainter, QPen, QPixmap, QShortcut
from PySide6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QFrame,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QMainWindow,
    QPlainTextEdit,
    QPushButton,
    QSizePolicy,
    QVBoxLayout,
    QWidget,
)

from .bar import Bar
from .duplex import Dialogue
from .protocol import DesktopError
from .session import Desktop
from .strata import Strata
from .trio import Trio
from .voice import Voice

STYLE = """
QWidget { background: #f1f5f5; color: #192f37; font: 14px "Microsoft YaHei UI", "Noto Sans CJK SC"; }
QFrame#card { background:white; border:1px solid #dce5e4; border-radius:14px; }
QLabel {background:transparent;}
QLabel#brand {font-size:24px;font-weight:750;color:#126558;}
QLabel#title {font-size:16px;font-weight:650;}
QLabel#muted {color:#5d737a; font-size:13px;}
QLabel#badge {background:#e0f2eb;color:#106851;border-radius:7px;padding:6px 10px;font-weight:650;}
QLabel#pending {background:#fff2d8;color:#83511b;border-radius:8px;padding:10px;font-weight:650;}
QLineEdit,QComboBox {background:#f8fbfb;border:1px solid #d6e1e1;border-radius:8px; padding:8px;}
QLineEdit:focus,QComboBox:focus {border:1px solid #168170;}
QCheckBox, QPlainTextEdit {background:transparent;border:none;}
QCheckBox {font-weight:600; color:#126558;}
QPushButton {background:white;border:1px solid #cedbd9;border-radius:8px;padding:8px 12px;font-weight:550;}
QPushButton:hover {border-color:#177262;color:#146655;}
QPushButton#primary {background:#136b5b;border-color:#136b5b;color:white;}
QPushButton#primary:hover {background:#0b5648;}
QPushButton#stop {color:#b53332;background:#fff6f3;border-color:#edc4bd;}
QPushButton#stop:hover {background:#ffe6dd;}
QPushButton:disabled,QPushButton#primary:disabled,QPushButton#stop:disabled {background:#f1f5f5;color:#869995;border-color:#e5eceb;}
"""

ACTIONS = {
    "click": "单击",
    "double_click": "双击",
    "type": "单击后输入",
    "scroll_up": "向上滚动 3 格",
    "scroll_down": "向下滚动 3 格",
}


def label(text="", style="", wrap=False):
    w = QLabel(text)
    w.setTextFormat(Qt.TextFormat.PlainText)
    w.setObjectName(style)
    w.setWordWrap(wrap)
    return w


def button(text, slot, style=""):
    w = QPushButton(text)
    w.setObjectName(style)
    w.setCursor(Qt.CursorShape.PointingHandCursor)
    w.clicked.connect(slot)
    return w


def row(layout, *items):
    line = QHBoxLayout()
    line.setSpacing(8)
    for item in items:
        if item is None:
            line.addStretch()
        else:
            line.addWidget(item)
    layout.addLayout(line)
    return line


def card(parent, weight=0):
    panel = QFrame()
    panel.setObjectName("card")
    inner = QVBoxLayout(panel)
    inner.setContentsMargins(18, 16, 18, 16)
    inner.setSpacing(12)
    parent.addWidget(panel, weight)
    return inner


class Preview(QWidget):
    picked = Signal(object, int, int)

    def __init__(self):
        super().__init__()
        self.setMinimumSize(320, 240)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Expanding)
        self.frame = self.marker = self.pixmap = None
        self.dest = QRect()

    def mousePressEvent(self, event):
        p = event.position().toPoint()
        r = self.dest
        if (
            event.button() == Qt.MouseButton.LeftButton
            and self.frame
            and not self.frame.window.readonly
            and r.contains(p)
        ):
            self.picked.emit(
                self.frame, (p.x() - r.x()) * 1000 // r.width(), (p.y() - r.y()) * 1000 // r.height()
            )

    def show_frame(self, frame, proposal):
        if self.frame is frame and self.marker is proposal:
            return
        if self.frame is not frame:
            self.pixmap = QPixmap.fromImage(ImageQt(frame.image.convert("RGBA"))) if frame else None
            self.setCursor(
                Qt.CursorShape.CrossCursor
                if frame and not frame.window.readonly
                else Qt.CursorShape.ArrowCursor
            )
        self.frame, self.marker = frame, proposal
        self.update()

    def paintEvent(self, event):
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor("#14272e"))
        p.drawRoundedRect(self.rect(), 10, 10)
        if not self.pixmap:
            x, y = self.width() // 2, self.height() // 2 - 30
            p.setPen(QPen(QColor("#81bfb0"), 2))
            p.drawRoundedRect(x - 32, y - 23, 64, 42, 5, 5)
            p.drawLine(x, y + 20, x, y + 28)
            p.drawLine(x - 12, y + 28, x + 12, y + 28)
            p.setPen(QColor("#d6e9e6"))
            p.drawText(
                self.rect().adjusted(0, 78, 0, 0), Qt.AlignmentFlag.AlignCenter, "选择窗口，开始本机预览"
            )
        else:
            p.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform)
            area = self.rect().adjusted(8, 8, -8, -8)
            size = self.pixmap.size().scaled(area.size(), Qt.AspectRatioMode.KeepAspectRatio)
            dest = QRect(0, 0, size.width(), size.height())
            dest.moveCenter(area.center())
            self.dest = dest
            p.drawPixmap(dest, self.pixmap)
            if self.marker:
                a = self.marker.action
                x = dest.x() + dest.width() * a.x // 1000
                y = dest.y() + dest.height() * a.y // 1000
                p.setBrush(QColor(248, 168, 21, 75))
                p.setPen(QPen(QColor("#0d2531"), 5))
                p.drawEllipse(x - 14, y - 14, 28, 28)
                p.setPen(QPen(QColor("#ffbc38"), 3))
                p.drawEllipse(x - 14, y - 14, 28, 28)
                p.drawLine(x - 6, y, x + 6, y)
                p.drawLine(x, y - 6, x, y + 6)
        p.end()


class Panel(QMainWindow):
    def __init__(self, desk: Desktop, loop):
        super().__init__()
        self.desk, self.loop = desk, loop
        self.shown = None
        self.connecting = None
        self.sampling = None
        self.setWindowTitle("Flowdive  ·  桌面助手")
        self.setMinimumSize(960, 640)
        self.resize(1160, 740)
        self.setStyleSheet(STYLE)
        root = QWidget()
        self.setCentralWidget(root)
        outer = QVBoxLayout(root)
        outer.setContentsMargins(22, 16, 22, 18)
        outer.setSpacing(14)
        self.state = label("未采集", "badge")
        self.fold = button("悬浮条", self.compact, "primary")
        self.halt = button("停止共享   F8", self.stop, "stop")
        row(
            outer,
            label("Flowdive", "brand"),
            label("桌面助手", "title"),
            None,
            self.state,
            self.fold,
            self.halt,
        )

        content = QHBoxLayout()
        content.setSpacing(14)
        outer.addLayout(content, 1)
        left = card(content, 1)
        self.select = QComboBox()
        self.select.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Fixed)
        self.refresh = button("刷新", self.reload)
        self.start = button("开始预览", self.preview_start, "primary")
        row(left, self.select, self.refresh, self.start).setStretch(0, 1)
        self.preview = Preview()
        self.preview.picked.connect(self.pick)
        left.addWidget(self.preview, 1)
        self.info = label("尚未选取画面", "muted")
        self.hint = label("本机确认后才会操作", "muted")
        row(left, self.info, None, self.hint)
        self.chat = Dialogue()
        self.chat_btn = button("远程对话", self.toggle_chat)
        self.mic_btn = button("语音指令", self.toggle_mic, "primary")
        self.mic_text = label("", "muted", True)
        self.mic_text.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)
        row(left, self.mic_btn, self.chat_btn, self.mic_text).setStretch(2, 1)

        right = QVBoxLayout()
        content.addLayout(right)
        right.setSpacing(12)
        conn = card(right)
        conn.parentWidget().setFixedWidth(358)
        self.connect_btn = button("连接", self.connect_model)
        self.trio = QCheckBox("nemo-server 三模型")
        self.trio.setChecked(not os.getenv("FLOWLIVE_DESKTOP_API"))
        self.trio.setToolTip("关闭后仅使用下方的单模型接口")
        row(conn, self.trio, None, self.connect_btn)
        self.address = QLineEdit(os.getenv("FLOWLIVE_DESKTOP_API", "http://127.0.0.1:18080/v1"))
        self.address.setPlaceholderText("HTTPS 地址或本机转发地址")
        self.key = QLineEdit()
        self.key.setEchoMode(QLineEdit.EchoMode.Password)
        self.key.setPlaceholderText("Strata API 密钥 · 仅用于本次连接")
        self.key.setMaxLength(1024)
        self.key.setText(os.getenv("FLOWLIVE_DESKTOP_KEY", ""))
        self.key.returnPressed.connect(self.connect_model)
        self.model_name = label("先运行 Connect-nemo.cmd，连接时不传画面。", "muted", True)
        self.model_name.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)
        conn.addWidget(self.address)
        conn.addWidget(self.key)
        conn.addWidget(self.model_name)

        task = card(right, 1)
        task.parentWidget().setFixedWidth(358)
        self.goal = QLineEdit()
        self.goal.setMaxLength(320)
        self.goal.setPlaceholderText("例如，帮我在标题里输入周三例会")
        self.goal.textEdited.connect(self.revise)
        self.goal.returnPressed.connect(self.look)
        self.look_btn = button("看一眼", self.look)
        self.watch_btn = button("监测变化", self.watch)
        self.act_btn = button("定位一步", self.plan, "primary")
        self.auto = QCheckBox("单窗口自主执行")
        self.auto.setToolTip("勾选后，点击开始任务或说「帮我…」，最多执行 10 步。")
        self.auto.clicked.connect(self.cancel)
        self.voice = Voice(desk, self.goal.setText, self.auto.isChecked)
        row(task, label("本轮指令", "title"), None, self.auto)
        task.addWidget(self.goal)
        row(task, self.look_btn, self.watch_btn, self.act_btn)
        self.disclosure = label(
            "监测会发送画面。指令本机转写，远程对话会发送声音。按 F8 停止全部。", "muted", True
        )
        task.addWidget(self.disclosure)
        self.output = QPlainTextEdit()
        self.output.setReadOnly(True)
        self.output.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Ignored)
        self.output.setMinimumHeight(60)
        task.addWidget(self.output, 1)
        self.action = label("", "pending", True)
        self.action.setSizePolicy(QSizePolicy.Policy.Ignored, QSizePolicy.Policy.Preferred)
        task.addWidget(self.action)
        self.reject = button("取消", self.cancel)
        self.approve = button("确认执行一次", self.confirm, "primary")
        row(task, self.reject, self.approve)
        self.escape = QShortcut(QKeySequence("Escape"), self, activated=self.stop)
        self.bar = Bar(self)
        self.reload()
        self.sync()
        self.sampler = QTimer(self, timeout=self.sample)
        self.sampler.start(150)
        self.timer = QTimer(self, timeout=self.pump)
        self.timer.start(10)

    def reload(self):
        self.select.clear()
        for w in self.desk.surface.windows():
            self.select.addItem(w.title, w)
        if self.select.count() == 0:
            self.desk.message = "没有可用窗口。请打开目标程序并刷新。"

    def preview_start(self):
        target = self.select.currentData()
        if target and not self.desk.target:
            self.desk.start(target)
            self.sample()
            self.sync()

    def sample(self):
        if self.desk.target and (self.sampling is None or self.sampling.done()):
            self.sampling = self.loop.create_task(self.desk.sample())

    def pump(self):
        self.desk.tick()
        self.voice.pump()
        self.loop.call_soon(self.loop.stop)
        self.loop.run_forever()
        self.sync()

    def call(self, fun, *args, **kwargs):
        epoch = self.desk.epoch

        def deliver():
            if epoch != self.desk.epoch:
                return
            try:
                fun(*args, **kwargs)
            except DesktopError as e:
                self.desk.message = str(e)

        self.loop.call_soon(deliver)

    def connect_model(self):
        if self.connecting:
            return
        if self.desk.model:
            self.stop()
            self.loop.create_task(self.desk.model.close())
            self.desk.model = None
            self.model_name.setText("已断开，密钥已清空。")
            self.sync()
            return
        try:
            client = (Trio if self.trio.isChecked() else Strata)(self.address.text(), self.key.text())
        except DesktopError as e:
            self.model_name.setText(str(e))
            return
        self.model_name.setText("正在核对模型…")
        self.connecting = self.loop.create_task(self.probe(client))
        self.sync()

    async def probe(self, client):
        try:
            name = await client.connect()
            self.desk.model = client
            self.key.clear()
            self.model_name.setToolTip(name)
            self.model_name.setText(
                "Qwen4 · GUI-Owl · MiniCPM-o 已连接" if isinstance(client, Trio) else name
            )
        except DesktopError as e:
            self.model_name.setText(str(e))
        finally:
            if self.desk.model is not client:
                await client.close()
            self.connecting = None

    def look(self):
        self.call(self.desk.ask, self.goal.text())

    def pick(self, frame, x, y):
        try:
            self.desk.point(frame, x, y)
        except DesktopError as exc:
            self.desk.message = str(exc)
        self.sync()

    def compact(self):
        if self.desk.target:
            self.bar.present()
            self.hide()

    def expand(self):
        self.showNormal()
        self.bar.hide()
        self.raise_()
        self.activateWindow()

    def take_over(self):
        self.voice.close()
        self.chat.close()
        self.cancel()

    def toggle_chat(self):
        if self.chat.enabled:
            self.chat.close()
            self.voice.notice = "远程对话已结束。"
        elif isinstance(self.desk.model, Trio):
            self.voice.close()
            self.desk.interrupt()
            self.chat.start(self.loop)
        self.sync()

    def plan(self):
        if self.auto.isChecked():
            self.compact()
        self.call(self.desk.ask, self.goal.text(), observe=False, auto=self.auto.isChecked())

    def toggle_mic(self):
        if self.voice.enabled:
            self.voice.close()
            self.cancel()
        else:
            self.chat.close()
            self.voice.start(self.loop)
        self.sync()

    def watch(self):
        if self.desk.watching:
            self.desk.end_watch()
            self.sync()
        else:
            self.call(self.desk.ask, self.goal.text(), watch=True)

    def revise(self):
        if self.desk.pending or self.desk.busy or self.desk.paused or self.desk.drive or self.voice.enabled:
            self.cancel()

    def cancel(self):
        self.desk.interrupt()
        self.sync()

    def confirm(self):
        self.call(self.desk.confirm, self.shown)

    def stop(self):
        self.desk.stop()
        self.voice.close()
        self.chat.close()
        self.goal.clear()
        self.sync()

    def sync(self):
        d = self.desk
        live = d.target is not None
        ready = d.latest is not None and d.model is not None and not d.executing
        self.fold.setEnabled(live)
        self.state.setText(("监测中 · " if d.watching and d.status != "监测变化" else "") + d.status)
        self.shown = d.pending
        self.start.setEnabled(not live and self.select.count() > 0)
        self.select.setEnabled(not live)
        self.refresh.setEnabled(not live)
        self.halt.setEnabled(live)
        if not live:
            if self.goal.text():
                self.goal.clear()
            if self.bar.isVisible():
                self.expand()
            self.chat.close()
            self.auto.setChecked(False)
            if self.voice.enabled:
                self.voice.close()
        self.goal.setEnabled(live)
        self.auto.setEnabled(live and not d.target.readonly)
        self.act_btn.setText("开始任务" if self.auto.isChecked() else "定位一步")
        self.mic_btn.setEnabled(ready or self.voice.enabled)
        self.mic_btn.setText("关指令" if self.voice.enabled else "语音指令")
        self.chat_btn.setEnabled((live and isinstance(d.model, Trio)) or self.chat.enabled)
        self.chat_btn.setText("挂断" if self.chat.enabled else "远程对话")
        self.mic_text.setText((self.chat.notice or self.voice.notice)[:55])
        self.trio.setEnabled(not self.connecting and not d.model)
        self.connect_btn.setText("断开" if d.model else "连接")
        self.connect_btn.setEnabled(not self.connecting)
        self.address.setEnabled(not self.connecting and not d.model)
        self.key.setVisible(not d.model)
        self.key.setEnabled(not self.connecting)
        self.look_btn.setEnabled(ready)
        self.watch_btn.setEnabled(ready or d.watching)
        self.watch_btn.setText("结束监测" if d.watching else "监测变化")
        self.act_btn.setEnabled(
            not self.chat.enabled and ready and not d.target.readonly and bool(self.goal.text().strip())
        )
        self.reject.setEnabled(bool(d.pending or d.busy or d.paused or d.drive))
        self.approve.setEnabled(bool(d.pending))
        result = d.message + ("\n\n最近操作\n" + "\n".join(d.trace[-4:]) if d.trace else "")
        if d.watching:
            result += "\n\n监测 · " + (d.watch_message or "等待分析…")
        if self.chat.enabled:
            result += "\n\n远程对话 · " + self.chat.reply
        if d.offer or d.paused:
            result += "\n请在悬浮条中跟随对话框或继续任务。"
        if self.output.toPlainText() != result:
            self.output.setPlainText(result)
        self.action.setVisible(bool(d.pending))
        if d.pending:
            a = d.pending.action
            x, y = d.pending.frame.pixel(a)
            note = f"「{a.text}」" if a.text else ""
            remain = max(0, int(d.pending.expires - d.now() + 0.99))
            phrase = d.pending.phrase
            voice = f"\n可说「{phrase}」" if self.voice.enabled and phrase else ""
            self.action.setText(f"{ACTIONS[a.kind]}{note}  ·  ({x}, {y})  ·  {remain} 秒{voice}")
        f = d.latest
        self.hint.setText(
            "自主执行 · 最多 10 步"
            if self.auto.isChecked()
            else ("点击画面可选取落点" if f and not f.window.readonly else "主屏幕仅观察")
        )
        if f:
            scope = "整屏只读" if f.window.readonly else "窗口"
            self.info.setText(f"{scope}    {f.image.width} × {f.image.height}    ·    第 {d.count} 帧")
        else:
            self.info.setText("等待最新画面" if live else "未采集")
        if self.bar.isVisible():
            self.bar.sync()
        else:
            self.preview.show_frame(f, d.pending)

    def closeEvent(self, event):
        self.timer.stop()
        self.sampler.stop()
        self.stop()
        self.bar.deleteLater()
        event.accept()
