"""No physical display or model is touched by these tests."""

import asyncio
import ctypes
import json

import httpx
import pytest
from PIL import Image
from pydantic import ValidationError

from flowlive.desktop.protocol import DesktopError, Frame, Observation, Step, Suggestion, Window
from flowlive.desktop.session import Desktop
from flowlive.desktop.strata import Strata, api_base
from flowlive.desktop.voice import Voice
from flowlive.desktop.windows import Input, Windows, packets

WINDOW = Window(21, 92, "便签")
SCREEN = Window(0, 0, "主屏幕", readonly=True)
CLICK = Suggestion(kind="click", x=501, y=998, reason="保存按钮", text="")


class Surface:
    def __init__(self):
        self.frame = Frame(WINDOW, (-900, 80), Image.new("RGB", (800, 500), "white"))
        self.dispatches = []
        self.halt = False
        self.focus = True

    def stopped(self):
        return self.halt

    async def capture(self, window):
        return self.frame

    def focused(self, window):
        return self.focus

    def activate(self, window):
        if not self.focus:
            raise DesktopError("拒绝激活")

    async def dispatch(self, frame, action):
        self.dispatches.append((frame, action))

    def update(self, *, window=WINDOW, origin=(-900, 80), image=None):
        self.frame = Frame(window, origin, image or self.frame.image)


class Model:
    def __init__(self):
        self.result = CLICK
        self.calls = []

    async def infer(self, frame, goal, *, observe):
        self.calls.append((frame, goal, observe))
        return self.result


@pytest.fixture
async def desk():
    d = Desktop(Surface(), clock=lambda: 100.0)
    d.model = Model()
    d.start(WINDOW)
    await d.sample()
    yield d
    d.stop()


async def propose(d, goal="点一下保存"):
    d.ask(goal, observe=False)
    await d._job
    return d.pending


async def test_confirm_single_use_and_mapping(desk):
    proposal = await propose(desk)
    assert proposal and proposal.frame.pixel(proposal.action) == (400, 499)
    assert not desk.surface.dispatches
    desk.confirm(proposal)
    with pytest.raises(DesktopError):
        desk.confirm(proposal)
    await desk._job
    assert desk.surface.dispatches == [(proposal.frame, CLICK)]
    assert not desk.pending and not desk.latest
    await desk.sample()
    with pytest.raises(DesktopError):
        desk.confirm(proposal)


async def test_local_preview_point_without_network(desk):
    desk.model = None
    desk.point(desk.latest, 400, 220)
    assert desk.pending.action.kind == "click"
    assert not desk.surface.dispatches
    desk.confirm(desk.pending)
    await desk._job
    assert len(desk.surface.dispatches) == 1


@pytest.mark.parametrize("change", ["pixel", "position", "size", "title", "focus", "pid", "content"])
async def test_checks_new_capture_after_confirm(desk, change):
    proposal = await propose(desk)
    s = desk.surface
    if change == "pixel":
        im = s.frame.image.copy()
        im.putpixel((400, 499), (0, 0, 0))
        s.update(image=im)
    elif change == "position":
        s.update(origin=(10, 5))
    elif change == "size":
        s.update(image=Image.new("RGB", (799, 500), "white"))
    elif change == "title":
        s.update(window=Window(WINDOW.handle, WINDOW.pid, "其他文件"))
    elif change == "pid":
        s.update(window=Window(WINDOW.handle, 99, "便签"))
    elif change == "content":
        im = s.frame.image.copy()
        im.paste("black", (0, 0, 350, 200))
        s.update(image=im)
    elif change == "focus":
        s.focus = False
    desk.confirm(proposal)
    await desk._job
    assert not desk.pending and not s.dispatches


async def test_expiry_supersession_and_stop(desk):
    first = await propose(desk)
    second = await propose(desk)
    with pytest.raises(DesktopError):
        desk.confirm(first)
    desk.now = lambda: 126
    with pytest.raises(DesktopError):
        desk.confirm(second)
    third = await propose(desk)
    desk.surface.halt = True
    with pytest.raises(DesktopError):
        desk.confirm(third)
    assert not desk.surface.dispatches and not desk.target and not desk.latest


async def test_f8_during_activation(desk):
    p = await propose(desk)
    desk.confirm(p)
    task = desk._job
    await asyncio.sleep(0)
    desk.surface.halt = True
    desk.tick()
    await asyncio.gather(task, return_exceptions=True)
    assert not desk.target and not desk.pending and not desk.surface.dispatches


async def test_no_old_reply_after_stop_and_new_target(desk):
    started = asyncio.Event()

    async def late(*args, **kwargs):
        started.set()
        try:
            await asyncio.Event().wait()
        except asyncio.CancelledError:
            return CLICK

    desk.model.infer = late
    desk.ask("保存", observe=False)
    old = desk._job
    await started.wait()
    desk.ask("停止")
    desk.start(SCREEN)
    await old
    assert not desk.pending and desk.target == SCREEN and not desk.surface.dispatches


async def test_no_late_frame_after_stop(desk):
    ready = asyncio.Event()

    async def wait_capture(target):
        await ready.wait()
        return desk.surface.frame

    desk.surface.capture = wait_capture
    task = asyncio.create_task(desk.sample())
    await asyncio.sleep(0)
    desk.stop()
    ready.set()
    await task
    assert not desk.latest and not desk.target


async def test_observe_is_read_only_even_with_malformed_model(desk):
    desk.ask("状态", watch=True)
    await desk._job
    assert not desk.watching and not desk.pending
    assert not desk.surface.dispatches
    desk.surface.update(window=SCREEN)
    desk.start(SCREEN)
    await desk.sample()
    with pytest.raises(DesktopError):
        desk.ask("保存", observe=False)
    with pytest.raises(DesktopError):
        desk.point(desk.latest, 5, 6)
    with pytest.raises(DesktopError):
        desk.ask("保存", observe=False, watch=True)


async def test_monitor_coalesces_changed_frames_without_queue(desk):
    model = desk.model
    model.result = Observation(summary="现在为空")
    assert not model.calls
    desk.ask("帮我留意这个窗口", watch=True)
    await desk._job
    await desk.sample()
    assert len(model.calls) == 1
    desk.surface.update(image=Image.new("RGB", (800, 500), "red"))
    await desk.sample()
    assert len(model.calls) == 1
    desk.now = lambda: 104
    desk.surface.update(image=Image.new("RGB", (800, 500), "blue"))
    await desk.sample()
    await desk._job
    assert len(model.calls) == 2 and model.calls[-1][0] is desk.latest
    desk.now = lambda: 111
    await desk.sample()
    assert len(model.calls) == 2
    desk.cancel()
    assert not desk.watching and not desk.busy


@pytest.mark.parametrize(
    "invalid",
    [
        "http://some.domain",
        "file:///tmp/a",
        "javascript:run",
        "http://127.0.0.1@other.com",
        "https://user:k@test.invalid",
        "https://host/v1?q=1",
        "https://localhost:70000",
        "http://localhost.invalid/v1",
        "https://foo/#x",
        "https://bad\\host",
    ],
)
def test_endpoint_rules(invalid):
    with pytest.raises(DesktopError):
        api_base(invalid)
    assert api_base("http://127.0.0.1:18080") == "http://127.0.0.1:18080/v1/"
    assert api_base("https://server.invalid/v1/") == "https://server.invalid/v1/"


def test_schema_and_native_unicode():
    action = Suggestion(kind="type", x=310, y=221, text="标题🙂", reason="便签")
    action.validate_for("输入标题🙂")
    with pytest.raises(DesktopError):
        action.validate_for("帮我看看")
    for fields in (
        dict(kind="shell"),
        dict(x=-1),
        dict(x=True),
        dict(y=1000),
        dict(text="echo\n"),
        dict(text="\x00"),
        dict(command="abc"),
        dict(kind="click"),
    ):
        with pytest.raises(ValidationError):
            Suggestion.model_validate({**action.model_dump(), **fields})
    events = packets(action)
    assert ctypes.sizeof(Input) == (40 if ctypes.sizeof(ctypes.c_void_p) == 8 else 28)
    assert [e.packet.mouse.flags for e in events[:2]] == [2, 4]
    assert [e.packet.key.flags for e in events[2:]] == [4, 6] * 4
    assert b"".join(e.packet.key.scan.to_bytes(2, "little") for e in events[2::2]) == action.text.encode(
        "utf-16-le"
    )
    assert (
        packets(Suggestion(kind="scroll_down", x=11, y=0, text="", reason="看下方"))[0].packet.mouse.data
        == 2**32 - 360
    )


def test_native_focus_and_occlusion(desk):
    class API:
        def GetForegroundWindow(self):
            return WINDOW.handle

        def WindowFromPoint(self, p):
            return 18

        def GetAncestor(self, h, root):
            return 99

        def GetAsyncKeyState(self, k):
            return 0

    win = Windows.__new__(Windows)
    win.u = API()
    win._geometry = lambda target: (target, desk.latest.origin, desk.latest.image.size)
    with pytest.raises(DesktopError, match="遮挡"):
        win._check_focus(desk.latest, None)
    win.u.GetAncestor = lambda h, r: WINDOW.handle
    win._check_focus(desk.latest, None)
    win.u.GetForegroundWindow = lambda: 99
    with pytest.raises(DesktopError, match="焦点"):
        win._check_focus(desk.latest, None)


async def test_strata_contract(desk):
    requests = []

    def handler(r):
        requests.append(r)
        assert r.headers["Authorization"] == "Bearer test-key"
        if r.url.path == "/v1/models":
            return httpx.Response(
                200,
                json={
                    "data": [
                        {"id": "ignore", "architecture": {"input_modalities": ["text"]}},
                        {"id": "Qwen4", "architecture": {"input_modalities": ["image", "text"]}},
                    ]
                },
            )
        assert r.url.path == "/v1/chat/completions"
        body = json.loads(r.content)
        assert body["model"] == "Qwen4" and body["response_format"]["type"] == "json_schema"
        assert b"test-key" not in r.content
        content = body["messages"][-1]["content"]
        assert content[0]["image_url"]["url"].startswith("data:image/png;base64,")
        assert content[1]["text"] == "保存"
        return httpx.Response(
            200,
            json={"choices": [{"finish_reason": "stop", "message": {"content": CLICK.model_dump_json()}}]},
        )

    client = Strata("https://model.invalid", "test-key", transport=httpx.MockTransport(handler))
    assert await client.connect() == "Qwen4"
    assert len(requests) == 1 and not requests[0].content
    assert await client.infer(desk.latest, "保存", observe=False) == CLICK
    assert len(requests) == 2


@pytest.mark.parametrize(
    ("code", "reason", "content"),
    [
        (302, "stop", CLICK.model_dump_json()),
        (401, "stop", "secret"),
        (200, "length", CLICK.model_dump_json()),
        (200, "stop", '{"kind":"click","x":1,"x":2,"y":2,"text":"","reason":"保存"}'),
        (200, "stop", '{"kind":"type","x":0,"y":2,"text":"secret","reason":"保存"}'),
        (200, "stop", '{"kind":"run","command":"secret"}'),
    ],
)
async def test_invalid_model_responses_fail_closed(code, reason, content, desk):
    def handler(r):
        assert r.url.host == "model.invalid"
        return httpx.Response(
            code,
            headers={"Location": "https://bad.invalid"},
            json={"choices": [{"finish_reason": reason, "message": {"content": content}}]},
        )

    client = Strata("https://model.invalid", "test-key", transport=httpx.MockTransport(handler))
    client.model = "Qwen"
    with pytest.raises(DesktopError) as e:
        await client.infer(desk.latest, "保存", observe=False)
    assert "secret" not in str(e.value) and "test-key" not in str(e.value)


def step(kind="click", target="保存", **kwargs):
    return Step(
        kind=kind,
        x=500,
        y=400,
        target=target,
        reason="下一步",
        text=kwargs.get("value", ""),
        review=kwargs.get("review", False),
    )


class Script:
    def __init__(self, *steps):
        self.steps = list(steps)
        self.histories = []

    async def infer(self, frame, goal, *, observe, history):
        assert not observe
        self.histories.append(history)
        return self.steps.pop(0)


async def next_action(d):
    previous = d.now()
    d.now = lambda: previous + 1
    await d.sample()
    if d.busy:
        await d._job


async def test_autonomous_latest_frame_loop_and_completion(desk):
    desk.model = Script(step("type", "姓名", value="小王"), step(), step("done", ""))
    desk.ask("帮我在姓名里输入小王再点保存", auto=True)
    assert not desk.surface.dispatches
    await next_action(desk)
    assert len(desk.surface.dispatches) == 1
    assert not desk.pending
    desk.surface.update(image=Image.new("RGB", (800, 500), "red"))
    await next_action(desk)
    desk.surface.update(image=Image.new("RGB", (800, 500), "green"))
    await next_action(desk)
    assert len(desk.surface.dispatches) == 2 and desk.drive is None
    assert [len(h) for h in desk.model.histories] == [0, 1, 2]
    assert desk.status == "模型判断完成"


@pytest.mark.parametrize(
    "risky",
    [
        step(target="删除"),
        step(target="Submit"),
        step(review=True),
        step(target=""),
        step(target="付款"),
        step(target="发送消息"),
    ],
)
async def test_auto_requires_review_for_possible_side_effect(desk, risky):
    desk.model = Script(risky, step("done", ""))
    desk.ask("帮我完成任务", auto=True)
    await next_action(desk)
    assert desk.pending and desk.drive and not desk.surface.dispatches
    await next_action(desk)
    assert len(desk.model.histories) == 1
    proposal = desk.pending
    desk.confirm(proposal)
    await desk._job
    assert len(desk.surface.dispatches) == 1
    await next_action(desk)
    assert not desk.drive and not desk.pending


async def test_repeated_and_timeout(desk):
    desk.model = Script(step(), step())
    desk.ask("帮我处理", auto=True)
    await next_action(desk)
    await next_action(desk)
    assert len(desk.surface.dispatches) == 1 and not desk.drive
    assert "重复操作" in desk.message
    desk.ask("帮我处理", auto=True)
    desk.now = lambda: 201
    desk.tick()
    assert not desk.drive and not desk.busy


async def test_auto_wont_reacquire_focus(desk):
    desk.model = Script(step())
    desk.ask("帮我处理", auto=True)
    desk.surface.focus = False
    await next_action(desk)
    assert not desk.surface.dispatches and not desk.drive


async def test_task_budget(desk):
    desk.model = Script(*[step("wait", "") for i in range(16)])
    desk.ask("帮我等待", auto=True)
    for _ in range(18):
        await next_action(desk)
    assert len(desk.model.histories) == 16
    assert not desk.drive and not desk.surface.dispatches


async def test_auto_discards_stale_model_target(desk):
    async def change_page(*args, **kwargs):
        desk.surface.update(image=Image.new("RGB", (800, 500), "green"))
        await desk.sample()
        return step()

    desk.model.infer = change_page
    desk.ask("帮我处理", auto=True)
    await next_action(desk)
    assert not desk.surface.dispatches and desk.status == "重新定位"


def speech(desk, transcript):
    class Recognizer:
        def transcribe(self, pcm):
            return transcript

    voice = Voice(desk, lambda goal: None, lambda: True, recognizer=Recognizer())
    voice.target = desk.target
    for _ in range(10):
        voice.feed(b"\xe8\x03" * 320)
    return voice


async def finish_speech(voice):
    for _ in range(27):
        voice.feed(bytes(640))
    if voice.job:
        await voice.job


async def test_voice_barge_in_and_local_stop(desk):
    desk.model = Script(step())
    desk.ask("帮我处理", auto=True)
    voice = speech(desk, "停止操作")
    assert not desk.drive and not desk.surface.dispatches
    await finish_speech(voice)
    assert not voice.enabled and not desk.target and not desk.busy


async def test_voice_replaces_task_without_old_action(desk):
    desk.model = Script(step())
    desk.ask("帮我处理", auto=True)
    voice = speech(desk, "帮我点一下绿色按钮")
    await finish_speech(voice)
    assert desk.drive.goal == "帮我点一下绿色按钮"
    await next_action(desk)
    assert len(desk.surface.dispatches) == 1


async def test_ambient_speech_no_execution_or_upload(desk):
    for text in ("你好", "确认执行", "关闭网页", "喂", "继续", "横直"):
        voice = speech(desk, text)
        await finish_speech(voice)
        assert not desk.model.calls and not desk.busy and not desk.drive


async def test_f8_cancels_late_transcript(desk):
    import threading

    waiting = threading.Event()

    def slow(pcm):
        waiting.wait(1)
        return "帮我保存"

    voice = speech(desk, "")
    voice.recognizer.transcribe = slow
    for _ in range(27):
        voice.feed(bytes(640))
    await asyncio.sleep(0.02)
    desk.surface.halt = True
    desk.tick()
    waiting.set()
    await voice.job
    assert not desk.drive and not desk.target and not desk.busy


async def test_auto_text_must_be_literal(desk):
    desk.model = Script(step("type", "标题", value="这段文字来自网页"))
    desk.ask("帮我写个标题", auto=True)
    await next_action(desk)
    assert not desk.surface.dispatches and not desk.drive and not desk.pending


async def test_local_confirmation_phrase_is_bound_to_one_proposal(desk):
    p = await propose(desk)
    assert p.phrase
    wrong = speech(desk, "确认一下")
    await finish_speech(wrong)
    assert desk.pending is p and not desk.surface.dispatches
    voice = speech(desk, p.phrase)
    await finish_speech(voice)
    await desk._job
    assert len(desk.surface.dispatches) == 1
    await desk.sample()
    await finish_speech(speech(desk, p.phrase))
    assert len(desk.surface.dispatches) == 1
    p = await propose(desk, "帮我提交")
    assert not p.phrase


async def test_unicode_not_sent_if_click_opens_another_window(desk):
    class User:
        def SetCursorPos(self, x, y):
            self.x, self.y = x, y
            return True

        def GetCursorPos(self, ptr):
            ptr._obj.x, ptr._obj.y = self.x, self.y
            return True

    win = Windows.__new__(Windows)
    win.u = User()
    sent = []

    def check(frame, p):
        if sent:
            raise DesktopError("焦点已切换")

    win._check_focus = check
    win._send = sent.append
    with pytest.raises(DesktopError, match="焦点"):
        await win.dispatch(desk.latest, step("type", "姓名", value="小王"))
    assert len(sent) == 1 and len(sent[0]) == 2 and all(e.kind == 0 for e in sent[0])
    assert (win.u.x, win.u.y) == (-500, 280)


class WatchScript(Script):
    def __init__(self, *steps):
        super().__init__(*steps)
        self.seen = []

    async def watch(self, frame, goal):
        self.seen.append((frame, goal))
        return Observation(summary="页面 " + frame.window.title)


async def test_watch_survives_execution_navigation_and_takeover(desk):
    desk.model = WatchScript(step(), step("done", ""))
    desk.ask("看状态", watch=True)
    await desk._watch
    desk.ask("帮我点一下保存", auto=True)
    await next_action(desk)
    assert len(desk.surface.dispatches) == 1
    assert desk.watching and desk.latest is None
    new_page = Window(WINDOW.handle, WINDOW.pid, "结果")
    desk.surface.update(window=new_page, image=Image.new("RGB", (720, 640), "yellow"))
    await next_action(desk)
    if desk._watch:
        await desk._watch
    assert desk.model.seen[-1] == (desk.latest, "看状态")
    assert desk.watch_message == "页面 结果"
    assert desk.drive is None and desk.watching
    desk.interrupt()
    assert desk.watching and not desk.drive
    desk.surface.halt = True
    desk.tick()
    assert not desk.watching and not desk.target and not desk._watch


async def test_watch_does_not_block_or_overwrite_review(desk):
    gate = asyncio.Event()

    async def slow(frame, goal):
        await gate.wait()
        return Observation(summary="旧页面")

    desk.model.watch = slow
    desk.ask("看状态", watch=True)
    task = desk._watch
    p = await propose(desk)
    desk.confirm(p)
    await desk._action
    gate.set()
    await asyncio.gather(task, return_exceptions=True)
    assert len(desk.surface.dispatches) == 1 and desk.watching
    assert "旧页面" not in desk.message and not desk.watch_message


async def test_switch_focus_keeps_original_watch_and_explicit_resume(desk):
    desk.model = WatchScript(step(), step("done", ""))
    desk.ask("", watch=True)
    await desk._watch
    desk.ask("帮我点击保存", auto=True)
    await next_action(desk)
    desk.surface.focus = False
    await next_action(desk)
    assert desk.paused and desk.watching and desk.target == WINDOW
    assert not desk.offer and not desk.drive and len(desk.surface.dispatches) == 1
    with pytest.raises(DesktopError):
        desk.resume()
    desk.surface.focus = True
    await next_action(desk)
    assert desk.paused and not desk.drive
    desk.resume()
    assert not desk.latest
    await next_action(desk)
    assert len(desk.model.histories[-1]) == 1 and desk.watching


async def test_dialog_needs_unchanged_local_offer_and_reverts_on_return(desk):
    child = Window(55, WINDOW.pid, "选项")
    desktop = desk.surface
    desktop.dialog = lambda _: child
    desktop.focused = lambda w: w == child
    desk.model = WatchScript()
    desk.ask("监测", watch=True)
    await desk._watch
    await desk.sample()
    assert desk.offer == child and desk.target == WINDOW
    desktop.dialog = lambda _: Window(66, WINDOW.pid, "第二个对话框")
    with pytest.raises(DesktopError):
        desk.follow(child)
    assert desk.target == WINDOW
    desktop.dialog = lambda _: child
    desk.follow(child)
    assert not desk.latest and desk.target == child and desk.watching
    desktop.update(window=child)
    await desk.sample()
    await desk._watch
    assert desk.watch_message == "页面 选项"
    desktop.update()
    desktop.dialog = lambda _: None
    desktop.focused = lambda w: w == WINDOW
    await desk.sample()
    await desk._watch
    assert desk.latest.window == WINDOW and desk.watching and not desk.parent
    assert not desktop.dispatches


async def test_transient_capture_cannot_reuse_previous_approval(desk):
    from flowlive.desktop.protocol import TransientCapture

    await propose(desk)
    desk.model = WatchScript()
    desk.ask("", watch=True)
    await desk._watch
    capture = desk.surface.capture

    async def minimized(target):
        raise TransientCapture()

    desk.surface.capture = minimized
    await desk.sample()
    assert not desk.latest and not desk.pending and desk.watching
    desk.surface.capture = capture
    await desk.sample()
    await desk._watch
    assert desk.latest and desk.watching and not desk.surface.dispatches


async def test_disconnect_retains_history_but_requires_local_resume(desk):
    from flowlive.desktop.strata import ModelUnavailable

    class Unreachable(WatchScript):
        async def infer(self, *a, **k):
            raise ModelUnavailable("offline")

    desk.model = Unreachable()
    desk.ask("", watch=True)
    await desk._watch
    desk.ask("帮我找按钮", auto=True)
    await next_action(desk)
    assert desk.watching and desk.paused and not desk.drive
    desk.model = WatchScript(step())
    await next_action(desk)
    assert desk.paused and not desk.surface.dispatches
    desk.resume()
    await next_action(desk)
    assert len(desk.surface.dispatches) == 1
