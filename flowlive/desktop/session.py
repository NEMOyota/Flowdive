"""One selected window, one latest frame, independent observation and input lifetimes."""

from __future__ import annotations

import asyncio
import secrets
import time
from dataclasses import dataclass

from flowlive.core.memory import STOP, compact

from .drive import RISK, Drive
from .protocol import DesktopError, Frame, Observation, Step, Suggestion, Surface, TransientCapture, Window
from .strata import ModelUnavailable, Strata
from .trio import Trio


@dataclass(frozen=True, eq=False)
class Proposal:
    frame: Frame
    action: Suggestion
    goal: str
    expires: float
    phrase: str = ""


class Desktop:
    WATCH_SECONDS = 3
    CONFIRM_SECONDS = 25

    def __init__(self, surface: Surface, clock=time.monotonic):
        self.surface = surface
        self.now = clock
        self.model: Strata | Trio | None = None
        self.target: Window | None = None
        self.latest: Frame | None = None
        self.pending: Proposal | None = None
        self.drive: Drive | None = None
        self.trace: list[str] = []
        self.message = "选择要共享的窗口，预览仅在本机显示。"
        self.status = "未采集"
        self.watching = False
        self.watch_goal = ""
        self._last_seen: Frame | None = None
        self._next_watch = 0.0
        self._action: asyncio.Task | None = None
        self._watch: asyncio.Task | None = None
        self.watch_message = ""
        self.paused: Drive | None = None
        self.offer: Window | None = None
        self.parent: Window | None = None
        self._epoch = 0
        self._sampling = False
        self.executing = False
        self.count = 0

    @property
    def busy(self):
        return self._action is not None

    @property
    def epoch(self):
        return self._epoch

    @property
    def _job(self):
        return self._action or self._watch

    def interrupt(self):
        """Take over input, including late plans/ASR, without revoking the selected watch."""
        self._epoch += 1
        if self._action:
            if self._action is not asyncio.current_task(loop=self._action.get_loop()):
                self._action.cancel()
            self._action = None
        self.pending = None
        self.drive = None
        self.paused = None
        self.executing = False
        self.status = self.resting
        self.message = "已交还操作，继续监测。" if self.watching else "已取消。已送出的输入无法撤回。"

    @property
    def resting(self):
        return "监测变化" if self.watching else ("本机预览" if self.target else "未采集")

    def _invalidate_watch(self):
        if self._watch:
            self._watch.cancel()
            self._watch = None
        self._last_seen = None
        self._next_watch = 0
        self.watch_message = ""

    def end_watch(self):
        self.watching = False
        self.watch_goal = ""
        self._invalidate_watch()
        if self.status == "监测变化":
            self.status = self.resting

    def cancel(self):
        self.end_watch()
        self.interrupt()

    def _observe_latest(self):
        self.watch_message = "正在分析最新画面…"
        self._next_watch = self.now() + self.WATCH_SECONDS
        self._watch = asyncio.create_task(self._monitor(self.latest, self.watch_goal))

    async def _monitor(self, frame, goal):
        # An old response may arrive after cancellation, navigation or an input dispatch.
        task = asyncio.current_task()
        try:
            watch = getattr(self.model, "watch", None)
            result = (
                await watch(frame, goal) if watch else await self.model.infer(frame, goal, observe=True)
            )
            if task is not self._watch:
                return
            if not isinstance(result, Observation):
                self.watching = False
                self.watch_message = "拒绝非观察结果，监测已关闭。"
                return
            self._last_seen = frame
            if self.latest and not frame.changed(self.latest):
                self.watch_message = result.summary
            else:
                self.watch_message = "画面有变化，等待最新结果。"
        except Exception:
            if task is self._watch:
                self.watch_message = "监测连接中断，稍后重试。"
                self._next_watch = self.now() + 6
        finally:
            if task is self._watch:
                self._watch = None

    def _pause(self, reason):
        run = self.drive or self.paused
        self.interrupt()
        self.paused = run
        self.status = "暂停操作"
        self.message = reason

    def _candidate(self):
        if not self.target or self.target.readonly:
            return None
        return getattr(self.surface, "dialog", lambda _: None)(self.target)

    def follow(self, offered):
        """Only the local bar can opt into a newly visible owned dialog."""
        if self.executing or not offered or offered != self.offer or offered != self._candidate():
            raise DesktopError("对话框已变化，请重新核对。")
        self.parent = self.target
        self._switch(offered)

    def _switch(self, target):
        self._pause("已切换采集窗口，待新画面可用后可继续。")
        self._invalidate_watch()
        self.offer = self.latest = None
        self.target = target
        if not self.paused:
            self.status = self.resting

    def resume(self):
        self.tick()
        if not self.paused or not self.latest or not self.surface.focused(self.target):
            raise DesktopError("请先切回已共享的窗口，再从悬浮条继续。")
        run = self.paused
        self.interrupt()
        self.drive = run
        self.latest = None
        run.ready = self.now() + 0.2
        self.status = "等待新画面"
        self.message = "重新采集并规划，旧坐标已作废。"

    def stop(self, message="已停止采集和分析，所有待确认操作已撤销。"):
        self.cancel()
        self.parent = self.offer = self.target = self.latest = None
        self.trace.clear()
        self.count = 0
        self.status = "未采集"
        self.message = message

    def start(self, target: Window):
        self.stop()
        self.target = target
        self.status = "本机预览"
        self.message = "仅本机可见。点击「看一眼」分析当前画面，或开启变化监测。"

    def tick(self):
        if self.target and self.surface.stopped():
            self.stop()
        elif (run := self.drive or self.paused) and self.now() >= run.deadline:
            self.interrupt()
            self.message = "已到本轮 90 秒上限，停止执行。"
        elif self.pending and self.now() >= self.pending.expires:
            self.interrupt()
            self.message = "建议已过期，请重新定位。"

    async def _capture(self, target: Window) -> Frame:
        async with asyncio.timeout(3):
            frame = await self.surface.capture(target)
        if (frame.window.handle, frame.window.pid, frame.window.readonly) != (
            target.handle,
            target.pid,
            target.readonly,
        ):
            raise DesktopError("目标已切换。")
        return frame

    async def sample(self):
        if not self.target or self._sampling or self.executing:
            return
        self._sampling = True
        epoch = self._epoch
        try:
            if self.parent and self.surface.focused(self.parent):
                self._switch(self.parent)
                self.parent = None
                epoch = self._epoch
            self.offer = None if self.parent else self._candidate()
            if self.drive and not self.pending and not self.surface.focused(self.target):
                self._pause("已切换窗口，原窗口仍在采集。请切回后继续，或手动跟随对话框。")
                epoch = self._epoch
            frame = await self._capture(self.target)
            if self._epoch != epoch:
                return
            if self.status == "等待窗口恢复":
                self.status = "暂停操作" if self.paused else self.resting
            self.latest = frame
            self.count += 1
            if self.pending:
                try:
                    self.pending.frame.check(frame, self.pending.action)
                except DesktopError as e:
                    self.interrupt()
                    self.message = str(e)
            if (
                self.watching
                and self._watch is None
                and self.now() >= self._next_watch
                and (self._last_seen is None or self._last_seen.changed(frame))
            ):
                self._observe_latest()
            if self.drive and not self.pending and not self.busy and self.now() >= self.drive.ready:
                if not self.surface.focused(self.target):
                    self._pause("焦点已切换，请切回后继续。")
                    return
                self._request(self.drive.goal, False)
        except TransientCapture:
            if self._epoch == epoch:
                if self.drive or self.pending or self.busy:
                    self._pause("窗口暂不可见，等待恢复后请重新核对。")
                self.latest = None
                self.status = "等待窗口恢复"
                self._invalidate_watch()
        except Exception as exc:
            if self._epoch == epoch and self.parent:
                self._switch(self.parent)
                self.parent = None
            elif self._epoch == epoch:
                self.stop(str(exc) if isinstance(exc, DesktopError) else "无法采集目标窗口，已停止。")
        finally:
            self._sampling = False

    def _require_ready(self):
        if not self.latest or not self.target:
            raise DesktopError("请先开始本机预览。")
        if self.executing:
            raise DesktopError("正在核对本次输入。")
        if not self.model:
            raise DesktopError("请先连接模型。")

    def ask(self, goal: str, *, observe=True, watch=False, auto=False):
        goal = goal.strip()
        if STOP.fullmatch(compact(goal)):
            self.stop()
            return
        self._require_ready()
        if auto:
            observe = False
        if not observe and (not goal or watch or self.target.readonly):
            raise DesktopError("执行前请选定一个可控窗口，并填写操作指令。")
        if len(goal) > 320:
            raise DesktopError("指令过长。")
        if watch:
            self._invalidate_watch()
            self.watching = True
            self.watch_goal = goal
            if not (self.drive or self.paused or self.pending or self.busy):
                self.status = self.resting
                self.message = "正在监测所选画面。"
            self._observe_latest()
            return
        self.interrupt()
        self.trace.clear()
        if auto:
            self.drive = Drive(goal, self.now() + 90)
            self.drive.ready = self.now() + 0.2
            self.status = "准备自主执行"
            self.message = "正在激活选中的窗口，获取最新画面…"
            try:
                self.surface.activate(self.target)
            except DesktopError:
                self.interrupt()
                raise
            return
        self._request(goal, observe)

    def _request(self, goal, observe):
        self.status = "正在观察" if observe else "正在定位"
        self.message = "正在分析最新截图…"
        if self.drive:
            if self.drive.attempts >= Drive.MAX_CALLS or self.now() >= self.drive.deadline:
                self.interrupt()
                self.message = "任务达到观察上限，已暂停。"
                return
            self.drive.attempts += 1
            self.status = f"自主任务 · 已操作 {len(self.drive.history)} 步"
            self.message = "正在核对当前画面，规划下一步…"
        self._action = asyncio.create_task(self._infer(self._epoch, self.latest, goal, observe))

    def point(self, frame: Frame, x: int, y: int):
        """A local click on the preview uses exactly the same approval path."""
        if not self.target or self.target.readonly or frame is not self.latest or self.executing:
            raise DesktopError("请选择可控窗口的当前画面。")
        self.interrupt()
        click = Suggestion(kind="click", x=x, y=y, text="", reason="手动选择的位置")
        self.pending = Proposal(frame, click, "", self.now() + self.CONFIRM_SECONDS)
        self.status = "等待确认"
        self.message = "已选中预览中的位置。请核对黄色标记，确认后单击一次。"

    async def _infer(self, epoch, frame, goal, observe):
        try:
            extra = {"history": list(self.drive.history)} if self.drive else {}
            result = await self.model.infer(frame, goal, observe=observe, **extra)
            if epoch != self._epoch:
                return
            self.status = "监测变化" if self.watching else "本机预览"
            if self.drive:
                await self._step(epoch, frame, result)
            elif observe:
                if not isinstance(result, Observation):
                    raise DesktopError("观察模式拒绝操作建议。")
                self.status = "观察结果"
                self.message = result.summary
            elif result.kind == "answer":
                self.message = result.reason
            else:
                result.validate_for(goal)
                frame.check(self.latest, result)
                phrase = ""
                if not getattr(result, "review", False) and not RISK.search(
                    goal + " " + result.reason + " " + getattr(result, "target", "")
                ):
                    phrase = "确认" + "".join(secrets.choice("二三四五六七八九") for _ in range(2))
                self.pending = Proposal(frame, result, goal, self.now() + self.CONFIRM_SECONDS, phrase)
                self.status = "等待确认"
                self.message = result.reason
        except Exception as exc:
            if epoch == self._epoch:
                if isinstance(exc, ModelUnavailable) and self.drive:
                    self._pause("连接中断。请检查隧道，恢复后点击继续。")
                else:
                    self.drive = None
                    self.status = "任务已暂停"
                    self.message = (
                        str(exc) if isinstance(exc, DesktopError) else "模型请求失败，已暂停分析。"
                    )
        finally:
            if self._action is asyncio.current_task():
                self._action = None

    async def _step(self, epoch, frame, result):
        run = self.drive
        if not self.surface.focused(self.target):
            self._pause("已切换窗口，请切回后继续。")
            return
        if not isinstance(result, Step):
            raise DesktopError("未收到可核对的下一步。")
        if self.now() >= run.deadline:
            raise DesktopError("本轮任务已超时。")
        if result.kind == "wait":
            run.ready = self.now() + 0.65
            self.status = "等待画面"
            self.message = result.reason
            return
        try:
            if result.kind in ("answer", "done", "ask"):
                if frame.changed(self.latest):
                    raise DesktopError("画面过期")
                self.status = {"done": "模型判断完成", "ask": "需要帮助", "answer": "观察结果"}[result.kind]
                self.message = result.reason
                self.drive = None
                return
            frame.check(self.latest, result)
        except DesktopError:
            run.failures += 1
            if run.failures > 2:
                raise DesktopError("画面持续变化，请等待稳定后重试。") from None
            run.ready = self.now() + 0.3
            self.status = "重新定位"
            self.message = "旧落点已丢弃，等待新的画面。"
            return
        result.validate_for(run.goal)
        proposal = Proposal(frame, result, run.goal, min(run.deadline, self.now() + self.CONFIRM_SECONDS))
        if run.decide(frame, result):
            self.pending = proposal
            self.status = "需要核对"
            self.message = result.reason
            return
        self.executing = True
        self.status = "执行前核对"
        self.message = result.reason
        await self._execute(epoch, proposal, automatic=True)

    def confirm(self, proposal: Proposal):
        self.tick()
        if (
            not proposal
            or proposal is not self.pending
            or self.busy
            or not self.target
            or self.target.readonly
        ):
            raise DesktopError("没有有效的待确认操作。")
        self.pending = None
        self.executing = True
        self.status = "操作前核对"
        self.message = "正在核对窗口、画面和焦点…"
        self._action = asyncio.create_task(self._execute(self._epoch, proposal))

    async def _execute(self, epoch, proposal, *, automatic=False):
        try:
            if not automatic:
                self.surface.activate(self.target)
                await asyncio.sleep(0.18)
            elif not self.surface.focused(self.target):
                raise DesktopError("焦点已切换，已停止当前任务。")
            if self._epoch != epoch:
                return
            current = await self._capture(self.target)
            if self._epoch != epoch:
                return
            proposal.frame.check(current, proposal.action)
            proposal.action.validate_for(proposal.goal)
            if self.now() >= proposal.expires:
                raise DesktopError("建议已过期，已取消。")
            if self.surface.stopped():
                self.stop()
                return
            # No await between the final checks and dispatch. Never retry uncertain input.
            await self.surface.dispatch(current, proposal.action)
            if epoch != self._epoch:
                return
            self.message = "已发送一次输入，请核对窗口中的实际结果。"
            if self.drive:
                self.drive.record(current, proposal.action, self.now())
                self.trace.append(
                    f"{len(self.drive.history)} · {proposal.action.target or proposal.action.kind}"
                )
                self.message = "已发送输入，等待新画面核对。"
            self._epoch += 1  # discard captures started before dispatch
            self.latest = None
            self._invalidate_watch()
        except Exception as exc:
            if self._epoch == epoch:
                self.drive = None
                self.message = str(exc) if isinstance(exc, DesktopError) else "操作未能确认，请核对窗口。"
        finally:
            if self._action is asyncio.current_task():
                self.status = "等待新画面" if self.drive else self.resting
                self.executing = False
                self._action = None
