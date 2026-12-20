"""A non-activating controller over the current application, never a second session."""

import weakref

from PySide6.QtCore import Qt
from PySide6.QtWidgets import QFrame, QHBoxLayout, QLabel, QPushButton, QVBoxLayout, QWidget

STYLE = """
QFrame#shell {background:#102d34; border:1px solid #305158; border-radius:20px;}
QLabel {background:transparent; color:#effbf9; font:600 13px "Microsoft YaHei UI", "Noto Sans CJK SC";}
QLabel#grip {color:#78e6cb;font-size:16px;}
QLabel#detail {color:#b6d2d6;font-weight:400;}
QPushButton {border:none;background:#22454c;color:#effbf9;border-radius:11px;padding:9px 10px;
font:600 13px "Microsoft YaHei UI", "Noto Sans CJK SC";}
QPushButton:hover {background:#38636a;}
QPushButton:checked, QPushButton#main {background:#7be4c6;color:#102e31;}
QPushButton#main:hover {background:#a5f0db;}
QPushButton#halt {background:#532f36;color:#ffbcb5;}
QPushButton#halt:hover {background:#783e46;}
QPushButton:disabled {background:#1c3940;color:#809da1;}
"""


class Grip(QLabel):
    offset = None

    def mousePressEvent(self, event):
        if event.button() == Qt.MouseButton.LeftButton:
            self.offset = event.globalPosition().toPoint() - self.window().pos()

    def mouseMoveEvent(self, event):
        if self.offset is not None and event.buttons() & Qt.MouseButton.LeftButton:
            self.window().move(event.globalPosition().toPoint() - self.offset)

    def mouseReleaseEvent(self, event):
        self.offset = None


class Bar(QWidget):
    def __init__(self, panel):
        flags = Qt.WindowType
        super().__init__(
            None,
            flags.Tool
            | flags.FramelessWindowHint
            | flags.WindowStaysOnTopHint
            | flags.WindowDoesNotAcceptFocus,
        )
        self.panel = weakref.proxy(panel)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setWindowTitle("Flowdive")
        self.setStyleSheet(STYLE)
        outer = QHBoxLayout(self)
        outer.setContentsMargins(0, 0, 0, 0)
        shell = QFrame()
        shell.setObjectName("shell")
        outer.addWidget(shell)
        line = QHBoxLayout(shell)
        line.setContentsMargins(15, 9, 10, 9)
        line.setSpacing(6)
        grip = Grip("⠿  Flowdive")
        grip.setObjectName("grip")
        grip.setToolTip("按住拖动，避开操作区域")
        grip.setCursor(Qt.CursorShape.SizeAllCursor)
        line.addWidget(grip)
        line.addSpacing(5)
        status = QVBoxLayout()
        status.setSpacing(1)
        self.title, self.detail = QLabel(), QLabel()
        self.detail.setObjectName("detail")
        for label in (self.title, self.detail):
            label.setTextFormat(Qt.TextFormat.PlainText)
            label.setFixedWidth(198)
            status.addWidget(label)
        line.addLayout(status)
        line.addSpacing(3)

        def button(text, slot, name="", toggle=False):
            item = QPushButton(text)
            item.setObjectName(name)
            item.setFocusPolicy(Qt.FocusPolicy.NoFocus)
            item.setCheckable(toggle)
            item.setCursor(Qt.CursorShape.PointingHandCursor)
            item.clicked.connect(slot)
            line.addWidget(item)
            return item

        self.watch = button("监测", panel.watch, toggle=True)
        self.mic = button("指令", panel.toggle_mic, toggle=True)
        self.mic.setToolTip("指令语音发送至 nemo-server 转写，说「帮我…」下达操作指令")
        self.chat = button("对话", panel.toggle_chat, toggle=True)
        self.chat.setToolTip("与 MiniCPM-o 通话。此时麦克风音频发往服务器，语音不执行操作")
        self.primary = button("执行", self.next_action, "main")
        self.take = button("我来", panel.take_over)
        self.take.setToolTip("撤销当前任务和语音指令，保留监测")
        self.expand = button("展开", panel.expand)
        self.stop = button("停止 F8", panel.stop, "halt")
        self.first = True
        self.offered = None
        self.mode = ""

    def present(self):
        self.show()
        self.sync()
        if self.first:
            self.first = False
            area = self.panel.screen().availableGeometry()
            self.move(area.center().x() - self.width() // 2, area.top() + 18)

    def next_action(self):
        p = self.panel
        if self.mode == "跟随":
            p.call(p.desk.follow, self.offered)
        elif self.mode == "继续":
            p.call(p.desk.resume)
        elif self.mode in ("核对", "写指令"):
            p.expand()
        elif self.mode in ("执行", "定位"):
            p.plan()

    def sync(self):
        p, d = self.panel, self.panel.desk
        if not d.target:
            return
        f = d.latest
        self.offered = d.offer
        title = (f.window if f else d.target).title
        state = d.status
        detail = d.message
        if d.offer:
            mode = "跟随"
            state, detail = "发现所属对话框", "共享并跟随 · " + d.offer.title
        elif d.paused:
            mode = "继续"
        elif d.pending:
            mode = "核对"
            detail = d.pending.action.reason
        elif d.drive or d.busy:
            mode = "处理中"
        else:
            mode = (
                ("执行" if p.auto.isChecked() else "定位")
                if p.goal.text().strip() and not d.target.readonly
                else "写指令"
            )
            if p.chat.enabled:
                mode = "写指令"
                state, detail = "远程对话", p.chat.reply or p.chat.notice
            elif p.chat.notice:
                detail = p.chat.notice
            elif p.voice.enabled and (p.voice.started or p.voice.job or not d.watch_message):
                detail = p.voice.notice
            elif d.status == "监测变化" and d.watch_message:
                detail = d.watch_message
        if d.watching and state != "监测变化":
            state = "监测 · " + state
        for item, text in ((self.title, state + "  /  " + title), (self.detail, detail)):
            item.setToolTip(text)
            item.setText(item.fontMetrics().elidedText(text, Qt.TextElideMode.ElideRight, item.width()))
        self.mode = mode
        self.primary.setText(mode)
        self.primary.setToolTip(d.offer.title if d.offer else p.goal.text())
        self.primary.setEnabled(
            mode in ("核对", "跟随", "写指令")
            or (mode != "处理中" and bool(f) and bool(d.model) and not d.executing)
        )
        for dst, src, checked in (
            (self.watch, p.watch_btn, d.watching),
            (self.mic, p.mic_btn, p.voice.enabled),
            (self.chat, p.chat_btn, p.chat.enabled),
        ):
            dst.setChecked(checked)
            dst.setEnabled(src.isEnabled())
        self.take.setEnabled(p.reject.isEnabled() or p.voice.enabled or p.chat.enabled)
        if self.size() != self.sizeHint():
            self.adjustSize()

    def closeEvent(self, event):
        self.panel.stop()
        event.accept()
