"""Opt-in MiniCPM-o dialogue. No input or command interface is exposed to this stream."""

import asyncio
import base64
import json
from threading import Lock

from .voice import Microphone

SOCKET = "ws://127.0.0.1:18722/backend"


def packet(pcm):
    import numpy as np

    samples = np.frombuffer(pcm, dtype="<i2").astype("<f4") / 32768
    return json.dumps(
        {
            "type": "input.append",
            "input": {"audio_base64": base64.b64encode(samples.tobytes()).decode("ascii")},
        }
    )


class Speaker:
    """24 kHz float output, converted to the device rate without blocking the Qt thread."""

    def __init__(self):
        import sounddevice as sd

        self.buffer = bytearray()
        self.lock = Lock()
        self.rate = int(sd.query_devices(kind="output")["default_samplerate"])
        self.stream = sd.RawOutputStream(
            samplerate=self.rate, channels=1, dtype="float32", callback=self.render
        )
        self.stream.start()

    def render(self, out, frames, when, flags):
        count = frames * 4
        with self.lock:
            out[:] = bytes(self.buffer[:count]).ljust(count, b"\x00")
            del self.buffer[:count]

    def play(self, chunk):
        import numpy as np

        data = np.frombuffer(chunk, dtype="<f4")
        if not len(data) or not np.isfinite(data).all() or not self.stream.active:
            raise ValueError("invalid audio")
        if self.rate != 24000:
            positions = np.arange(round(len(data) * self.rate / 24000)) * 24000 / self.rate
            data = np.interp(positions, np.arange(len(data)), data)
        pcm = np.clip(data, -1, 1).astype("<f4").tobytes()
        with self.lock:
            if len(self.buffer) + len(pcm) > self.rate * 4 * 6:
                raise BufferError("audio backlog")
            self.buffer.extend(pcm)

    def flush(self):
        with self.lock:
            self.buffer.clear()

    def close(self):
        self.stream.abort(ignore_errors=True)
        self.stream.close(ignore_errors=True)
        self.flush()


async def negotiate(ws):
    await ws.send(json.dumps({"type": "session.init", "payload": {"mode": "full_duplex", "use_tts": True}}))
    reply = json.loads(await asyncio.wait_for(ws.recv(), 100))
    if reply.get("type") != "session.created":
        raise ValueError("session refused")


class Dialogue:
    def __init__(self):
        self.job = self.mic = self.speaker = None
        self.notice = ""
        self.reply = ""

    @property
    def enabled(self):
        return self.job is not None

    def start(self, loop):
        if not self.job:
            self.notice = "正在连接 MiniCPM-o…"
            self.reply = ""
            self.job = loop.create_task(self._run())

    def _release(self):
        if self.mic:
            self.mic.close()
            self.mic = None
        if self.speaker:
            self.speaker.close()
            self.speaker = None

    def close(self):
        if self.job:
            self.job.cancel()
            self.job = None
        self._release()
        self.notice = self.reply = ""

    async def _run(self):
        try:
            from websockets.asyncio.client import connect

            async with connect(
                SOCKET,
                proxy=None,
                close_timeout=2,
                max_size=12 * 1024 * 1024,
                ping_interval=None,
                open_timeout=8,
            ) as ws:
                await negotiate(ws)
                if self.job is not asyncio.current_task():
                    return
                self.speaker = Speaker()
                self.mic = Microphone()
                self.notice = "对话中 · 声音发往 nemo-server · 无操作权限"
                try:
                    async with asyncio.TaskGroup() as group:
                        group.create_task(self._send(ws))
                        group.create_task(self._listen(ws))
                finally:
                    if self.job is asyncio.current_task():
                        self._release()
        except Exception:
            if self.job is asyncio.current_task():
                self.notice = "对话已断开，请检查麦克风、耳机和 18722 转发。"
        finally:
            if self.job is asyncio.current_task():
                self._release()
                self.job = None

    async def _send(self, ws):
        buf = bytearray()
        while self.mic:
            for block in self.mic.drain():
                buf.extend(block)
                if len(buf) == 32000:
                    await asyncio.wait_for(ws.send(packet(buf)), 5)
                    buf.clear()
            await asyncio.sleep(0.04)

    async def _listen(self, ws):
        new_turn = True
        while self.speaker:
            event = json.loads(await asyncio.wait_for(ws.recv(), 20))
            kind = event.get("kind", event.get("type"))
            if kind == "listen":
                # comni assigns a new response_id per second, even within one sentence.
                new_turn = True
            elif kind == "text":
                if new_turn:
                    self.reply = ""
                    new_turn = False
                self.reply = (self.reply + event.get("text", ""))[-240:]
            elif kind == "audio" and event.get("audio"):
                self.speaker.play(base64.b64decode(event["audio"], validate=True))
            elif kind in ("interrupted", "response.cancelled"):
                self.speaker.flush()
            elif kind in ("error", "session.error", "session.closed"):
                raise ValueError("dialogue closed")
