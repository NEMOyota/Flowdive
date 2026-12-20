"""Flowdive command transcription on the CPU of the SSH host. No action dispatch."""

from __future__ import annotations

import hashlib
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

PORT = 18724
BASE = Path(__file__).resolve().parent
FILES = {
    "model.int8.onnx": "f36a0433bcf096bd6d6f11b80a3ac8bed110bdca632fe0d731df8d1a84475945",
    "tokens.txt": "59aba8873a2ed1e122c25fee421e25f283b63290efbde85c1f01a853d83cb6e6",
}


class Paraformer:
    def __init__(self, folder):
        import sherpa_onnx

        for name, expected in FILES.items():
            digest = hashlib.sha256()
            with (folder / name).open("rb") as f:
                while chunk := f.read(1024 * 1024):
                    digest.update(chunk)
            if digest.hexdigest() != expected:
                raise ValueError(f"Invalid checksum for {name}")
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


class Handler(BaseHTTPRequestHandler):
    timeout = 5

    def log_message(self, *args):
        # No request data, utterances, or transcripts in the journal.
        pass

    def reply(self, status, data=None):
        body = json.dumps(data or {}, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def allowed(self):
        return (
            self.headers.get_all("Host") == [f"127.0.0.1:{self.server.server_port}"]
            and "Origin" not in self.headers
            and "Transfer-Encoding" not in self.headers
        )

    def do_GET(self):
        if not self.allowed() or self.path != "/health":
            return self.reply(403)
        self.reply(200, {"status": "ok", "service": "flowdive-command-v1"})

    def do_POST(self):
        if not self.allowed() or self.path != "/v1/transcribe":
            return self.reply(403)
        if self.headers.get_all("Content-Type") != ["application/vnd.flowdive.ima-adpcm"]:
            return self.reply(415)
        lengths = self.headers.get_all("Content-Length") or []
        if len(lengths) != 1 or not lengths[0].isdigit() or len(lengths[0]) > 6:
            return self.reply(400)
        size = int(lengths[0])
        if not 160 <= size <= 160000 or size % 160:
            return self.reply(400)
        audio = self.rfile.read(size)
        if len(audio) != size:
            return self.reply(400)
        try:
            import audioop

            pcm, _ = audioop.adpcm2lin(audio, 2, None)
            text = self.server.recognizer.transcribe(pcm)
        except Exception:
            return self.reply(503)
        self.reply(200, {"text": text})


def serve(recognizer, port=PORT):
    # Serialize decoding: a single shared CPU recognizer and a bounded request backlog.
    server = HTTPServer(("127.0.0.1", port), Handler)
    server.recognizer = recognizer
    return server


if __name__ == "__main__":
    with serve(Paraformer(BASE / "model")) as service:
        service.serve_forever()
