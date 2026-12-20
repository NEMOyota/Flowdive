"""Local speech detection. Only completed commands go to the SSH-forwarded transcriber."""

from __future__ import annotations

import asyncio
import json
import re
from collections import deque

import httpx

from flowlive.core.media import VoiceGate
from flowlive.core.memory import STOP, compact

from .protocol import DesktopError
from .session import Desktop


class CommandASR:
    """The only endpoint that may supply a command transcript. Never share the planner's key."""

    def __init__(self, *, transport=None):
        self.transport = transport

    async def _request(self, method, path, pcm=None):
        headers = {"Content-Type": "application/vnd.flowdive.ima-adpcm"} if pcm is not None else {}
        try:
            async with (
                asyncio.timeout(10),
                httpx.AsyncClient(
                    base_url="http://127.0.0.1:18724",
                    timeout=httpx.Timeout(8, connect=3),
                    follow_redirects=False,
                    trust_env=False,
                    transport=self.transport,
                ) as client,
                client.stream(method, path, content=pcm, headers=headers) as response,
            ):
                response.raise_for_status()
                payload = bytearray()
                async for part in response.aiter_bytes():
                    if len(payload) + len(part) > 4096:
                        raise ValueError
                    payload.extend(part)
                obj = json.loads(payload)
                if not isinstance(obj, dict):
                    raise ValueError
                return obj
        except (httpx.HTTPError, TimeoutError, ValueError, RecursionError):
            raise DesktopError("指令转写不可用，请检查 18724 转发。仍可用文字或 F8。") from None

    async def check(self):
        if await self._request("GET", "/health") != {"service": "flowdive-command-v1", "status": "ok"}:
            raise DesktopError("未找到 nemo-server 指令转写服务。")

    async def transcribe(self, pcm):
        if not 640 <= len(pcm) <= 640000 or len(pcm) % 640:
            raise DesktopError("语音片段格式错误。")
        # Embedded CPython 3.12 ships audioop. Reset ADPCM state for every utterance.
        import audioop

        encoded, _ = audioop.lin2adpcm(pcm, 2, None)
        result = await self._request("POST", "/v1/transcribe", encoded)
        text = result.get("text")
        if (
            set(result) != {"text"}
            or not isinstance(text, str)
            or len(text) > 320
            or not text.isprintable()
        ):
            raise DesktopError("指令转写结果无效，已忽略。")
        return text.strip()


class Microphone:
    def __init__(self):
        import sounddevice as sd

        self.chunks = deque(maxlen=60)
        self.dropped = False

        def on_pcm(data, frames, when, status):
            if status or len(self.chunks) >= self.chunks.maxlen:
                self.dropped = True
            self.chunks.append(bytes(data))

        try:
            sd.check_input_settings(channels=1, samplerate=16000, dtype="int16")
            rate = 16000
        except sd.PortAudioError:
            rate = int(sd.query_devices(kind="input")["default_samplerate"])
        self.rate = rate
        self.stream = sd.RawInputStream(
            channels=1, dtype="int16", samplerate=rate, blocksize=round(rate * 0.02), callback=on_pcm
        )
        self.stream.start()

    def drain(self):
        if self.dropped or not self.stream.active:
            raise DesktopError("麦克风断开或音频丢帧，请重新开启语音。")
        while self.chunks:
            block = self.chunks.popleft()
            if self.rate != 16000:
                import numpy as np

                source = np.frombuffer(block, dtype="<i2")
                block = (
                    np.interp(np.arange(320) * len(source) / 320, np.arange(len(source)), source)
                    .astype("<i2")
                    .tobytes()
                )
            yield block

    def close(self):
        self.stream.close(ignore_errors=True)
        self.chunks.clear()


class Voice:
    """Speech onset revokes the old run before decoding. A late transcript cannot restart it."""

    def __init__(self, desk: Desktop, on_goal, auto, *, recognizer=None):
        self.desk, self.on_goal, self.auto = desk, on_goal, auto
        self.recognizer = recognizer or CommandASR()
        self.gate = VoiceGate(self.onset, self.finish, threshold=530, silence_frames=26)
        self.mic = None
        self.loop = None
        self.job = None
        self.notice = "开启后说「帮我…」执行，或说「看看…」提问。"
        self.epoch = -1
        self.phrase = ""
        self.started = False
        self.last = 0
        self.target = None

    @property
    def enabled(self):
        return self.target is not None

    def start(self, loop):
        if self.enabled or not self.desk.target or not self.desk.model:
            return
        self.target = self.desk.target
        self.loop = loop
        self.notice = "检查服务器指令转写…"
        self.job = loop.create_task(self._open())

    async def _open(self):
        try:
            await self.recognizer.check()
            if self.job is not asyncio.current_task() or self.target is not self.desk.target:
                return
            self.mic = Microphone()
            self.last = self.desk.now()
            self.notice = "服务器转写开启 · 说「帮我…」或「看看…」"
        except Exception as exc:
            self.target = None
            self.notice = str(exc) if isinstance(exc, DesktopError) else "请检查默认麦克风和麦克风权限。"
        finally:
            if self.job is asyncio.current_task():
                self.job = None

    def close(self, note="麦克风已关闭。"):
        self.target = None
        if self.job:
            self.job.cancel()
            self.job = None
        if self.mic:
            self.mic.close()
            self.mic = None
        self.gate.reset()
        self.started = False
        self.notice = note

    def pump(self):
        if not self.enabled:
            return
        if self.target is not self.desk.target:
            self.close()
        elif self.mic:
            try:
                if self.desk.now() - self.last > 120:
                    self.desk.interrupt()
                    self.close("两分钟没有语音，麦克风已关闭。")
                    return
                for block in self.mic.drain():
                    self.feed(block)
            except Exception:
                self.desk.interrupt()
                self.close("音频设备不可用，任务已停止。")

    def feed(self, block):
        self.gate.feed(block)
        # Ignore one-off clicks. After three loud 20 ms frames revoke the current generation.
        if self.gate.active and self.gate.voiced >= 3 and not self.started:
            if self.job:
                self.job.cancel()
            self.started = True
            self.last = self.desk.now()
            if self.desk.busy or (self.desk.drive and not self.desk.pending):
                self.desk.interrupt()
                self.desk.message = "检测到说话，上一任务已中止。"
            self.epoch = self.desk.epoch
            self.notice = "正在听…"

    def onset(self, utterance):
        self.started = False
        self.phrase = self.desk.pending.phrase if self.desk.pending else ""

    def finish(self, utterance, too_short):
        if too_short or not self.started or self.epoch != self.desk.epoch:
            return
        if self.job:
            self.job.cancel()
        self.notice = "服务器转写中…"
        self.job = (self.loop or asyncio.get_running_loop()).create_task(
            self.decode(bytes(utterance.buffer), self.epoch, self.phrase)
        )

    async def decode(self, pcm, epoch, phrase):
        try:
            transcript = await self.recognizer.transcribe(pcm)
            if (
                epoch != self.desk.epoch
                or self.target is not self.desk.target
                or self.job is not asyncio.current_task()
                or not self.enabled
            ):
                return
            if not transcript:
                self.notice = "没有听清，请再说一次。"
                return
            self.notice = "听到  " + transcript[:60]
            goal = transcript.strip()
            text = compact(goal)
            if (
                phrase
                and self.desk.pending
                and self.desk.pending.phrase == phrase
                and text.translate(str.maketrans("23456789", "二三四五六七八九")) == phrase
            ):
                self.desk.confirm(self.desk.pending)
                return
            if STOP.fullmatch(text) or text in (
                "停止执行",
                "停止监控",
                "停止任务",
                "停止操作",
                "关闭麦克风",
            ):
                self.desk.stop()
                self.target = None
                if self.mic:
                    self.mic.close()
                    self.mic = None
                self.gate.reset()
                self.notice = "已停止，麦克风已关闭。"
                return
            if not text or text.startswith(("取消", "暂停", "等等")):
                self.desk.interrupt()
                return
            read = text.startswith(("看看", "看一下", "现在", "监测"))
            if not read and not re.match(r"^(请)?(帮我|帮忙|小助手)", text):
                self.notice = "未派发 · 请用「帮我」或「看看」开头。"
                return
            self.on_goal(goal)
            if read or self.target.readonly:
                self.desk.ask(goal, watch=text.startswith("监测"))
            else:
                self.desk.ask(goal, observe=False, auto=self.auto())
        except Exception as exc:
            self.notice = str(exc) if isinstance(exc, DesktopError) else "没有听清，请再说一次。"
        finally:
            if self.job is asyncio.current_task():
                self.job = None
