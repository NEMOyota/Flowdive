"""Build the byte-identical portable package without running any downloaded code."""
import concurrent.futures
import hashlib
import json
import shutil
import subprocess
import tarfile
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
CACHE = Path("dependencies")
OUTPUT = Path("Flowdive-Windows-x64.zip")
MODEL_ARCHIVE = ("https://github.com/k2-fsa/sherpa-onnx/releases/download/"
                 "asr-models/sherpa-onnx-paraformer-zh-2023-09-14.tar.bz2")


def checksum(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def download(url, path, max_bytes):
    subprocess.run(["curl", "-fsSL", "--proto", "=https", "--retry", "2",
                    "--connect-timeout", "15", "--max-time", "160", "--max-filesize",
                    str(max_bytes), "-o", str(path), url], check=True)


def fetch(pkg):
    name, url, digest, size = pkg
    target = CACHE / name
    if not target.exists():
        try:
            download(url, target, size)
        except subprocess.CalledProcessError:
            if name != "model":
                raise
            archive = CACHE / "asr.tar.bz2"
            download(MODEL_ARCHIVE, archive, 250_000_000)
            with tarfile.open(archive, "r|bz2") as files:
                for member in files:
                    if (member.name.endswith("/model.int8.onnx") and
                            member.isreg() and member.size == size):
                        with files.extractfile(member) as src, target.open("wb") as dst:
                            shutil.copyfileobj(src, dst)
                        break
                else:
                    raise ValueError("Model missing from official release")
    if target.stat().st_size != size or checksum(target) != digest:
        raise ValueError("Dependency checksum failed for " + name)
    print("Verified", name, flush=True)
    return name, target


def sources(dependencies):
    CACHE.mkdir(exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        return dict(pool.map(fetch, dependencies))


def build():
    manifest = json.loads((HERE / "manifest.json").read_text(encoding="utf-8"))
    assets = sources(manifest["dependencies"])
    wheels = {n: zipfile.ZipFile(p) for n, p in assets.items() if n != "model"}
    wheels["overlay"] = zipfile.ZipFile(HERE / "overlay.zip")
    with zipfile.ZipFile(OUTPUT, "x", zipfile.ZIP_DEFLATED, compresslevel=4) as out:
        for filename, stamp, attrib, package, path in manifest["files"]:
            info = zipfile.ZipInfo(filename, tuple(stamp))
            info.external_attr = attrib
            if package == "model":
                data = assets["model"].read_bytes()
            else:
                data = wheels[package].read(path)
            out.writestr(info, data, compress_type=zipfile.ZIP_DEFLATED, compresslevel=4)
    if checksum(OUTPUT) != manifest["sha256"]:
        raise ValueError("Output differs from the tested archive")
    print("ZIP verified", manifest["sha256"])


if __name__ == "__main__":
    build()
