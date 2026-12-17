#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import shutil
import stat
import urllib.request
import zipfile


def parse_args():
    parser = argparse.ArgumentParser(
        description="Verify and extract the pinned stable-diffusion.cpp Vulkan asset."
    )
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--download", action="store_true")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.download == (args.archive is not None):
        parser.error("choose exactly one of --archive or --download")
    return args


def digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            hasher.update(block)
    return hasher.hexdigest()


def verify_archive(path, pin):
    if not path.is_file() or path.stat().st_size != pin["size"]:
        raise ValueError("stable-diffusion.cpp archive size mismatch")
    if digest(path) != pin["sha256"]:
        raise ValueError("stable-diffusion.cpp archive SHA-256 mismatch")


def safe_member(name):
    path = PurePosixPath(name)
    return (
        not path.is_absolute()
        and "\\" not in name
        and ".." not in path.parts
        and path.parts
    )


def main():
    args = parse_args()
    source_dir = Path(__file__).resolve().parent
    tools = json.loads((source_dir / "manifests" / "tools.json").read_text())
    pin = tools["stable_diffusion_cpp"]["windows_vulkan_archive"]
    output = args.output.resolve()
    if output.exists():
        raise ValueError(f"output already exists: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)

    if args.download:
        archive = output.parent / PurePosixPath(pin["url"]).name
        partial = archive.with_suffix(archive.suffix + ".partial")
        with urllib.request.urlopen(pin["url"], timeout=60) as response, partial.open("xb") as target:
            shutil.copyfileobj(response, target)
        verify_archive(partial, pin)
        partial.replace(archive)
    else:
        archive = args.archive.resolve()
        verify_archive(archive, pin)

    output.mkdir()
    try:
        with zipfile.ZipFile(archive) as bundle:
            for info in bundle.infolist():
                if not safe_member(info.filename):
                    raise ValueError(f"unsafe archive path: {info.filename}")
                mode = info.external_attr >> 16
                if stat.S_ISLNK(mode):
                    raise ValueError(f"archive symlink refused: {info.filename}")
            bundle.extractall(output)
        executables = list(output.rglob("sd-cli.exe"))
        if len(executables) != 1:
            raise ValueError("expected exactly one sd-cli.exe in pinned archive")
        print(executables[0])
    except Exception:
        shutil.rmtree(output, ignore_errors=True)
        raise


if __name__ == "__main__":
    main()
