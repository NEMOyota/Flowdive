import httpx
import pytest

from flowlive.desktop.protocol import DesktopError
from flowlive.desktop.voice import CommandASR


async def test_transcription_uses_only_tunnel_and_compressed_audio(monkeypatch):
    monkeypatch.setenv("HTTP_PROXY", "http://untrusted.invalid")
    samples = b"\x12\x34" * 320
    calls = []

    def handle(req):
        assert req.url.host == "127.0.0.1" and req.url.port == 18724
        assert "authorization" not in req.headers
        calls.append(req.url.path)
        if req.method == "GET":
            assert not req.content
            return httpx.Response(200, json={"status": "ok", "service": "flowdive-command-v1"})
        assert req.headers["content-type"] == "application/vnd.flowdive.ima-adpcm"
        assert len(req.content) == len(samples) // 4
        return httpx.Response(200, json={"text": "帮我点击姓名"})

    client = CommandASR(transport=httpx.MockTransport(handle))
    await client.check()
    assert await client.transcribe(samples) == "帮我点击姓名"
    for invalid in (b"", b"garbage", bytes(640640)):
        with pytest.raises(DesktopError):
            await client.transcribe(invalid)
    assert calls == ["/health", "/v1/transcribe"]


@pytest.mark.parametrize(
    "data",
    [
        {"text": None},
        {"action": "click"},
        {"text": "帮我点击", "action": "click"},
        {"text": "帮我\n换行"},
        {"text": "帮我" + "a" * 4000},
    ],
)
async def test_untrusted_transcription_is_rejected(data):
    client = CommandASR(transport=httpx.MockTransport(lambda _: httpx.Response(200, json=data)))
    with pytest.raises(DesktopError):
        await client.transcribe(bytes(640))


async def test_no_audio_redirect_or_retry():
    calls = []

    def handle(req):
        calls.append(req.url.host)
        return httpx.Response(307, headers={"Location": "https://other.invalid/"})

    client = CommandASR(transport=httpx.MockTransport(handle))
    with pytest.raises(DesktopError):
        await client.transcribe(bytes(640))
    assert calls == ["127.0.0.1"]
