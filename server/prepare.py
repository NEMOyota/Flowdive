"""Fetch verified CPU recognition weights on the Linux host only."""

import hashlib
import urllib.request as request

from command_asr import BASE, FILES

REPO = "csukuangfj/sherpa-onnx-paraformer-zh-2023-09-14"
REVISION = "def027084691107096b5ebba69785756d63de6c5"


def main():
    dest = BASE / "model"
    dest.mkdir(exist_ok=True)
    for name, expected in FILES.items():
        target = dest / name
        if target.exists():
            if hashlib.sha256(target.read_bytes()).hexdigest() == expected:
                continue
            raise SystemExit(f"校验失败，请检查 {target}")
        part = target.with_suffix(".download")
        for site in ("https://hf-mirror.com", "https://huggingface.co"):
            try:
                url = f"{site}/{REPO}/resolve/{REVISION}/{name}"
                digest = hashlib.sha256()
                with request.urlopen(url, timeout=60) as stream, part.open("wb") as out:
                    if not stream.url.startswith("https://"):
                        raise ValueError
                    while chunk := stream.read(1024 * 1024):
                        out.write(chunk)
                        digest.update(chunk)
                        if out.tell() > 244_000_000:
                            raise ValueError
                if digest.hexdigest() == expected:
                    part.replace(target)
                    break
            except (OSError, ValueError):
                continue
        else:
            raise SystemExit(f"未能下载校验通过的 {name}")


if __name__ == "__main__":
    main()
