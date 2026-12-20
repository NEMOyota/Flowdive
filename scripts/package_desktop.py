"""Build the Windows client from a staged embedded CPython tree and desktop.lock packages."""

import argparse
import hashlib
import re
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[1]
BASE = "Flowdive/"
QT_MODULES = ("Core", "Gui", "Widgets", "Network", "Test", "Svg", "PrintSupport")
QT_FILES = {f"Qt6{x}.dll" for x in QT_MODULES} | {f"Qt{x}.pyd" for x in QT_MODULES}
QT_FILES |= {"pyside6.abi3.dll", "plugins/platforms/qwindows.dll", "plugins/styles/qmodernwindowsstyle.dll"}
BANNED = re.compile(
    r"(^|/)(models?|sherpa[-_]onnx[^/]*|onnxruntime[^/]*)(/|$)|"
    r"\.(onnx|ort|ckpt|gguf|safetensors|pt|pth|tflite|key|env|log|wav|pyc)$",
    re.I,
)

NOTICE = """Flowdive Windows x64 portable client. No model weights are bundled.
Embedded CPython 3.12.10 x64, see runtime/LICENSE.txt.
https://www.python.org/ftp/python/3.12.10/python-3.12.10-embed-amd64.zip
Third-party dependencies retain their licenses. See requirements/desktop.lock and
runtime/Lib/site-packages/*.dist-info. Sources and package metadata: https://pypi.org/
Qt, PySide and Shiboken 6.10.2 are dynamically linked under LGPLv3. Users can replace
these components. The archive includes the unmodified libraries used by the desktop UI.
See LICENSES/LGPL-3 and LICENSES/GPL-3.
https://download.qt.io/archive/qt/6.10/6.10.2/
https://code.qt.io/cgit/pyside/pyside-setup.git/tree/?h=v6.10.2
https://code.qt.io/cgit/qt/qtbase.git/tree/?h=v6.10.2
"""


def keep_runtime(path):
    if any(part in {"Scripts", "bin", "__pycache__", "tests"} for part in path.parts):
        return False
    rel = path.as_posix().removeprefix("Lib/site-packages/")
    if rel.startswith(("sherpa_onnx", "onnxruntime")):
        return False
    if rel.startswith("_sounddevice_data/portaudio-binaries/libportaudio"):
        return path.name in ("libportaudio64bit.dll", "libportaudio64bit-asio.dll")
    if rel.startswith("PySide6/"):
        sub = rel.removeprefix("PySide6/")
        return (
            sub in QT_FILES
            or sub.startswith(("plugins/imageformats/", "msvcp", "vcruntime", "concrt"))
            or ("/" not in sub and sub.endswith(".py"))
        )
    return True


def build(out, runtime, licenses):
    portable = runtime is not None
    dst = out / ("Flowdive-Windows-x64.zip" if portable else "Flowdive-Desktop-source.zip")
    files = [
        "flowlive/__init__.py",
        "flowlive/core/__init__.py",
        "flowlive/core/protocol.py",
        "flowlive/core/memory.py",
        "flowlive/core/media.py",
        "Start-Flowdive.cmd",
        "Connect-nemo.cmd",
        "nemo_known_hosts",
        "docs/desktop.md",
        "requirements/desktop.lock",
        "requirements/desktop.in",
    ]
    files.extend(f.relative_to(ROOT).as_posix() for f in sorted((ROOT / "flowlive/desktop").glob("*.py")))
    if not portable:
        files.extend(
            [
                "pyproject.toml",
                "server/command_asr.py",
                "server/prepare.py",
                "server/requirements.txt",
                "server/flowdive-command.service",
                "server/README.md",
                "scripts/package_desktop.py",
                "tests/test_command_server.py",
            ]
        )
        files.extend(
            f.relative_to(ROOT).as_posix() for f in sorted((ROOT / "tests").glob("test_desktop*.py"))
        )
    with ZipFile(dst, "w", ZIP_DEFLATED, compresslevel=6) as z:
        for name in files:
            p = ROOT / name
            if name.endswith(".cmd"):
                z.writestr(BASE + name, p.read_text().replace("\n", "\r\n").encode("ascii"))
            else:
                z.write(p, BASE + name)
        example = ROOT / "flowlive/plugins/form/index.html"
        z.write(example if example.is_file() else ROOT / "Practice.html", BASE + "Practice.html")
        z.writestr(
            BASE + "使用说明.txt",
            (ROOT / "docs/desktop.md").read_text().replace("\n", "\r\n").encode("utf-8-sig"),
        )
        if portable:
            for p in sorted(runtime.rglob("*")):
                rel = p.relative_to(runtime)
                if p.is_file() and keep_runtime(rel):
                    z.write(p, BASE + "runtime/" + rel.as_posix())
            for name in ("LGPL-3", "GPL-3", "Apache-2.0"):
                z.write(licenses / name, BASE + "LICENSES/" + name)
            z.writestr(BASE + "NOTICE.txt", NOTICE)
    with ZipFile(dst) as z:
        names = z.namelist()
        if z.testzip() or len(names) != len({n.lower() for n in names}):
            raise ValueError("Invalid package")
        for n in names:
            if BANNED.search(n):
                raise ValueError(f"Unexpected file {n}")
        if portable:
            for f in (
                "python.exe",
                "python312.zip",
                "python312._pth",
                "Lib/site-packages/PySide6/plugins/platforms/qwindows.dll",
                "Lib/site-packages/websockets/asyncio/client.py",
                "Lib/site-packages/_sounddevice_data/portaudio-binaries/libportaudio64bit.dll",
            ):
                z.getinfo(BASE + "runtime/" + f)
        if any(n.endswith("flowlive/desktop/prepare.py") for n in names):
            raise ValueError("Unexpected local model bootstrap")
    return dst


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--runtime", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--licenses", default=Path("/usr/share/common-licenses"), type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    results = [build(args.out, runtime, args.licenses) for runtime in (None, args.runtime)]
    with (args.out / "SHA256SUMS.txt").open("w", encoding="ascii", newline="\n") as sums:
        for path in results:
            with path.open("rb") as f:
                digest = hashlib.file_digest(f, "sha256").hexdigest()
            sums.write(f"{digest}  {path.name}\n")
            print(path.name, path.stat().st_size, digest)


if __name__ == "__main__":
    main()
