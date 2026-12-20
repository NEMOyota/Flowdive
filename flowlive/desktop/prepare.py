"""Install just the optional offline speech assets for a source checkout."""

from pathlib import Path

import httpx

from .voice import ASR_DIR, FILES, valid

REPO = "csukuangfj/sherpa-onnx-paraformer-zh-2023-09-14"
REVISION = "def027084691107096b5ebba69785756d63de6c5"


def fetch(folder: Path = ASR_DIR):
    folder.mkdir(parents=True, exist_ok=True)
    for name in FILES:
        target = folder / name
        if valid(target):
            continue
        if target.exists():
            raise SystemExit(f"已有文件校验失败，请移开后重试 {target}")
        partial = target.with_suffix(target.suffix + ".part")
        for site in ("https://hf-mirror.com", "https://huggingface.co"):
            print("正在下载", name, site, flush=True)
            try:
                with httpx.stream(
                    "GET", f"{site}/{REPO}/resolve/{REVISION}/{name}", follow_redirects=True, timeout=45
                ) as r:
                    r.raise_for_status()
                    with partial.open("wb") as out:
                        for chunk in r.iter_bytes(1024 * 1024):
                            out.write(chunk)
                            if out.tell() > 244_000_000:
                                raise ValueError
                if valid(partial, expected=name):
                    partial.replace(target)
                    break
            except (httpx.HTTPError, ValueError):
                continue
        else:
            raise SystemExit(f"未能取得校验通过的 {name}，请检查网络后重试。")
    print("中文语音识别模型校验通过。")


if __name__ == "__main__":
    fetch()
