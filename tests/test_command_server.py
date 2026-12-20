import threading

import httpx

from server.command_asr import serve


def test_transcription_is_loopback_only_and_bounded():
    class Decoder:
        calls = []

        def transcribe(self, pcm):
            self.calls.append(pcm)
            return "帮我填写"

    decoder = Decoder()
    with serve(decoder, port=0) as service:
        worker = threading.Thread(target=service.serve_forever, daemon=True)
        worker.start()
        try:
            with httpx.Client(base_url=f"http://127.0.0.1:{service.server_port}", trust_env=False) as http:
                assert http.get("/health").json()["service"] == "flowdive-command-v1"
                path = "/v1/transcribe"
                audio = bytes(160)
                headers = {"Content-Type": "application/vnd.flowdive.ima-adpcm"}
                assert http.post(path, content=audio).status_code == 415
                assert http.post(path, headers=headers, content=bytes(12)).status_code == 400
                for more in ({"Origin": "http://other.invalid"}, {"Host": "other.invalid"}):
                    assert http.post(path, headers=headers | more, content=audio).status_code == 403
                result = http.post(path, headers=headers, content=audio)
                assert result.json() == {"text": "帮我填写"}
                assert result.headers["cache-control"] == "no-store"
                assert decoder.calls == [bytes(640)]
        finally:
            service.shutdown()
            worker.join(timeout=2)
