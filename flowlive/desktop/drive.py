"""Each task consumes the newest image. Never pre-authorize a list of actions."""

import re
from dataclasses import dataclass, field

from .protocol import DesktopError, Frame, Step

RISK = re.compile(
    r"发送|提交|删除|清空|卸载|付款|支付|购买|转账|充值|下单|确认|同意|允许|授权|共享|上传|发布|"
    r"密码|验证码|密钥|登录|注册|安装|下载|执行|覆盖|移除|格式化|永久|公开|关机|重启|"
    r"\b(send|submit|post|share|publish|pay|buy|purchase|delete|remove|upload|overwrite|"
    r"confirm|allow|accept|approve|install|download|run|password|token|login|sign in)\b",
    re.I,
)
SHELL = re.compile(
    r"\b(cmd|powershell|pwsh|terminal|bash|zsh|wsl|regedit)\b|终端|命令提示符|注册表编辑器", re.I
)


@dataclass
class Drive:
    goal: str
    deadline: float
    history: list[dict] = field(default_factory=list)
    ready: float = 0
    attempts: int = 0
    failures: int = 0
    last: Frame | None = None
    last_step: Step | None = None

    MAX_STEPS = 10
    MAX_CALLS = 16

    def decide(self, frame: Frame, action: Step) -> bool:
        """True means the step must be reviewed by a human."""
        if len(self.history) >= self.MAX_STEPS:
            raise DesktopError("已达到单次任务的操作上限，请核对结果。")
        if SHELL.search(frame.window.title):
            raise DesktopError("终端和系统命令窗口不支持自主操作。")
        prev = self.last_step
        if prev and self.last:
            close = abs(prev.x - action.x) < 18 and abs(prev.y - action.y) < 18
            if prev.kind == action.kind and close and not self.last.changed(frame):
                raise DesktopError("上一步后画面没有明显变化，已停止重复操作。")
            if action.kind == "type" and prev.kind == "type" and prev.text == action.text and close:
                raise DesktopError("已在此处输入过相同文字，请核对结果。")
        return (
            action.review
            or not action.target.strip()
            or bool(RISK.search(" ".join((self.goal, action.reason, action.target, action.text))))
        )

    def record(self, frame, action, now):
        self.history.append(action.model_dump(include={"kind", "x", "y", "target", "text"}))
        self.last, self.last_step = frame, action
        self.ready = now + 0.35
        self.failures = 0
