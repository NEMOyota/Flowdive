import asyncio
import base64
import json
import struct

import httpx
import pytest
from PIL import Image

from flowlive.desktop.duplex import Dialogue, negotiate, packet
from flowlive.desktop.protocol import DesktopError, Frame, Window
from flowlive.desktop.trio import Trio


@pytest.mark.parametrize("coord", ["[510,499]", "NONE", "[false,1]", "[810,650]", "[510,1000]"])
async def test_roles_and_credential_isolation(coord):
    screenshots = []
    s = {
        "kind": "click",
        "text": "",
        "target": "保存",
        "review": False,
        "x": 500,
        "y": 500,
        "reason": "定位",
    }

    def route(req):
        port = req.url.port
        if port == 18080:
            assert req.headers["authorization"] == "Bearer local-test"
        else:
            assert "authorization" not in req.headers
        if port == 18722:
            assert req.url.path == "/health"
            return httpx.Response(200, json={"status": "ok"})
        if req.method == "GET":
            return httpx.Response(200, json={"data": [{"id": "qwen" if port == 18080 else "gui-owl-8b"}]})
        body = json.loads(req.content)
        content = body["messages"][-1]["content"]
        screenshots.append(content[0]["image_url"]["url"])
        answer = json.dumps(s) if port == 18080 else ("状态正常" if body["max_tokens"] == 128 else coord)
        return httpx.Response(
            200, json={"choices": [{"finish_reason": "stop", "message": {"content": answer}}]}
        )

    client = Trio("http://127.0.0.1:18080/v1", "local-test", transport=httpx.MockTransport(route))
    try:
        await client.connect()
        frame = Frame(Window(1, 2, "测试"), (0, 0), Image.new("RGB", (320, 160)))
        assert (await client.watch(frame, "")).summary == "状态正常"
        if coord == "[510,499]":
            result = await client.infer(frame, "保存", observe=False, history=[])
            assert (result.x, result.y) == (510, 499)
        else:
            with pytest.raises(DesktopError):
                await client.infer(frame, "保存", observe=False)
        assert len(screenshots) == 3 and len(set(screenshots)) == 1
    finally:
        await client.close()


async def test_duplex_chunks_are_not_commands():
    pytest.importorskip("numpy")
    messages = iter(
        [
            {"type": "session.created"},
            {"type": "text", "response_id": "1", "text": "旧回答"},
            {"type": "listen"},
            {"type": "text", "response_id": "2", "text": "帮我"},
            {"type": "text", "response_id": "3", "text": "点击"},
            {"type": "audio", "audio": "AAAAAA=="},
            {"type": "session.closed"},
        ]
    )

    class WS:
        async def send(self, message):
            assert json.loads(message)["payload"] == {"mode": "full_duplex", "use_tts": True}

        async def recv(self):
            return json.dumps(next(messages))

    class FakeSpeaker:
        audio = []

        def play(self, chunk):
            self.audio.append(chunk)

    raw = base64.b64decode(json.loads(packet(struct.pack("<hh", 16384, -32768)))["input"]["audio_base64"])
    assert struct.unpack("<ff", raw) == (0.5, -1)
    d = Dialogue()
    d.speaker = FakeSpeaker()
    ws = WS()
    await negotiate(ws)
    with pytest.raises(ValueError):
        await asyncio.wait_for(d._listen(ws), 1)
    assert d.reply == "帮我点击" and d.speaker.audio == [bytes(4)]


@pytest.mark.parametrize("invalid", [True, False])
async def test_only_strata_json_error_gets_one_inference_retry(invalid):
    from flowlive.desktop.strata import ModelUnavailable, Strata

    prompts = []

    def route(req):
        prompts.append(json.loads(req.content)["messages"][0]["content"])
        if len(prompts) == 1:
            return httpx.Response(
                502,
                json={
                    "error": {
                        "message": "model did not return valid JSON" if invalid else "gateway unavailable"
                    }
                },
            )
        return httpx.Response(
            200,
            json={"choices": [{"finish_reason": "stop", "message": {"content": '{"summary":"已填完"}'}}]},
        )

    c = Strata("http://127.0.0.1:18080/v1", "", transport=httpx.MockTransport(route))
    c.model = "Qwen"
    f = Frame(Window(1, 2, "测试"), (0, 0), Image.new("RGB", (320, 160)))
    try:
        if invalid:
            assert (await c.infer(f, "状态", observe=True)).summary == "已填完"
            assert len(prompts) == 2 and prompts[0] != prompts[1]
        else:
            with pytest.raises(ModelUnavailable):
                await c.infer(f, "状态", observe=True)
            assert len(prompts) == 1
    finally:
        await c.close()
