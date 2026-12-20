"""Explicit microphone session. Raw PCM and speech recognition stay on this PC."""

from __future__ import annotations

import asyncio
import hashlib
import re
from collections import deque
from pathlib import Path

from flowlive.core.media import VoiceGate
from flowlive.core.memory import STOP, compact

from .protocol import DesktopError
from .session import Desktop

ASR_DIR = Path(__file__).resolve().parents[2] / "models" / "paraformer-zh"
FILES = {
    "model.int8.onnx": "f36a0433bcf096bd6d6f11b80a3ac8bed110bdca632fe0d731df8d1a84475945",
    "tokens.txt": "59aba8873a2ed1e122c25fee421e25f283b63290efbde85c1f01a853d83cb6e6",
}


def valid(path: Path, *, expected: str | None = None):
    if not path.is_file():
        return False
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest() == FILES[expected or path.name]


class Paraformer:
    def __init__(self, folder=ASR_DIR):
        import sherpa_onnx

        if not all(valid(folder / name) for name in FILES):
            raise DesktopError("请先运行语音模型准备命令。")
        self.model = sherpa_onnx.OfflineRecognizer.from_paraformer(
            paraformer=str(folder / "model.int8.onnx"),
            tokens=str(folder / "tokens.txt"),
            num_threads=3,
            provider="cpu",
        )

    def transcribe(self, pcm):
        import numpy as np

        stream = self.model.create_stream()
        stream.accept_waveform(16000, np.frombuffer(pcm, dtype="<i2").astype(np.float32) / 32768)
        self.model.decode_stream(stream)
        return stream.result.text.strip()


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
        self.recognizer = recognizer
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
        self.notice = "准备本地语音识别…"
        self.job = loop.create_task(self._open())

    async def _open(self):
        try:
            if not self.recognizer:
                self.recognizer = await asyncio.to_thread(Paraformer)
            if self.target is not self.desk.target:
                return
            self.mic = Microphone()
            self.last = self.desk.now()
            self.notice = "正在聆听 · 说「帮我…」或「看看…」"
        except Exception as exc:
            self.target = None
            self.notice = (
                str(exc) if isinstance(exc, DesktopError) else "请检查语音模型、默认麦克风和麦克风权限。"
            )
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
        self.notice = "本地识别中…"
        self.job = (self.loop or asyncio.get_running_loop()).create_task(
            self.decode(bytes(utterance.buffer), self.epoch, self.phrase)
        )

    async def decode(self, pcm, epoch, phrase):
        try:
            transcript = await asyncio.to_thread(self.recognizer.transcribe, pcm)
            if (
                epoch != self.desk.epoch
                or self.target is not self.desk.target
                or self.job is not asyncio.current_task()
                or not self.enabled
            ):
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
