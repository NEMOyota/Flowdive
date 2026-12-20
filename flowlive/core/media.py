"""20 ms frames of mono 16 kHz signed little-endian PCM. All VAD runs on CPU."""

import array
import asyncio
import io
import math
import sys
import wave
from collections import deque

RATE = 16000
BLOCK = 640


def wav_bytes(pcm: bytes, rate=RATE) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(pcm)
    return buf.getvalue()


def read_wav(data: bytes):
    with wave.open(io.BytesIO(data), "rb") as w:
        if w.getsampwidth() != 2 or w.getnchannels() != 1 or w.getcomptype() != "NONE":
            raise ValueError("需要 PCM16 单声道 WAV")
        return w.getframerate(), w.readframes(w.getnframes())


class Utterance:
    """One reader per live ASR call. A bounded segment is also available for fallback."""

    def __init__(self):
        self.queue = asyncio.Queue(maxsize=1040)
        self.buffer = bytearray()
        self.ended = asyncio.Event()

    def append(self, data):
        if not self.ended.is_set():
            self.buffer.extend(data)
            self.queue.put_nowait(data)

    def finish(self):
        if not self.ended.is_set():
            self.ended.set()
            self.queue.put_nowait(None)

    async def packets(self):
        while (packet := await self.queue.get()) is not None:
            yield packet


class VoiceGate:
    def __init__(self, onset, end, *, threshold=470, silence_frames=40):
        # Chinese clauses often have pauses >400 ms. This endpoint window
        # never delays the first voiced packet that pauses the controller.
        self.silence_frames = silence_frames
        self.onset, self.end = onset, end
        self.threshold = threshold
        self.pending = bytearray()
        self.reset()

    def reset(self):
        self.pending.clear()
        self.preroll = deque(maxlen=8)
        self.active = None
        self.voiced = self.silence = 0

    def feed(self, data):
        self.pending.extend(data)
        while len(self.pending) >= BLOCK:
            block = bytes(self.pending[:BLOCK])
            del self.pending[:BLOCK]
            samples = array.array("h", block)
            if sys.byteorder != "little":
                samples.byteswap()
            loud = math.sqrt(sum(i * i for i in samples) / len(samples)) >= self.threshold
            if self.active is None:
                self.preroll.append(block)
                if not loud:
                    continue
                self.active = Utterance()
                for part in self.preroll:
                    self.active.append(part)
                self.preroll.clear()
                self.onset(self.active)
            else:
                self.active.append(block)
            self.voiced += int(loud)
            self.silence = 0 if loud else self.silence + 1
            if self.silence >= self.silence_frames or len(self.active.buffer) >= 20 * RATE * 2:
                self.finish()

    def finish(self):
        if self.active:
            self.active.finish()
            self.end(self.active, self.voiced < 3)
        self.active = None
        self.voiced = self.silence = 0
