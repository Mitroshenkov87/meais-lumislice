#!/usr/bin/env python3
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import tempfile

CUDA_MARKERS = (
    "cudart",
    "cublas",
    "curand",
    "nvcuda",
    "nvrtc",
    "nvjitlink",
)


def parse_args():
    parser = argparse.ArgumentParser(
        description="Stage pinned Vulkan generation sidecars and their notices."
    )
    parser.add_argument("--platform", choices=("windows", "linux"), required=True)
    parser.add_argument("--gen", type=Path, required=True)
    parser.add_argument("--sd-cli", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    return parser.parse_args()


def digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            hasher.update(block)
    return hasher.hexdigest()


def require_binary(path, platform):
    if not path.is_file() or path.is_symlink():
        raise ValueError(f"regular binary required: {path}")
    size = path.stat().st_size
    if size < 4:
        raise ValueError(f"empty or truncated binary: {path}")
    with path.open("rb") as source:
        magic = source.read(4)
    expected = b"MZ" if platform == "windows" else b"\x7fELF"
    if not magic.startswith(expected):
        raise ValueError(f"{path} does not have the expected {platform} binary format")


def copy_binary(source, destination, platform):
    require_binary(source, platform)
    shutil.copy2(source, destination)
    destination.chmod(0o755)


def library_names(platform):
    if platform == "windows":
        return lambda path: path.suffix.lower() == ".dll"
    return lambda path: ".so" in path.name


def main():
    args = parse_args()
    source_dir = Path(__file__).resolve().parent
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists():
        if output.is_symlink() or not output.is_dir() or any(output.iterdir()):
            raise ValueError(f"output must be absent or an empty directory: {output}")
        output.rmdir()

    partial = Path(
        tempfile.mkdtemp(prefix=f".{output.name}.partial-", dir=output.parent)
    )
    try:
        suffix = ".exe" if args.platform == "windows" else ""
        gen_name = f"lumislice-gen-vulkan{suffix}"
        sd_name = f"sd-cli{suffix}"
        copy_binary(args.gen.resolve(), partial / gen_name, args.platform)
        copy_binary(args.sd_cli.resolve(), partial / sd_name, args.platform)

        is_library = library_names(args.platform)
        for source in sorted(args.sd_cli.resolve().parent.iterdir()):
            if source == args.sd_cli.resolve() or not source.is_file() or source.is_symlink():
                continue
            if is_library(source):
                if any(marker in source.name.lower() for marker in CUDA_MARKERS):
                    raise ValueError(f"CUDA runtime is forbidden in Vulkan package: {source}")
                shutil.copy2(source, partial / source.name)
                (partial / source.name).chmod(0o755)

        shutil.copytree(source_dir / "manifests", partial / "manifests")
        shutil.copytree(source_dir / "licenses", partial / "licenses")
        tools = json.loads((source_dir / "manifests" / "tools.json").read_text())
        artifacts = []
        for path in sorted(partial.iterdir()):
            if not path.is_file():
                continue
            lower = path.name.lower()
            if any(marker in lower for marker in CUDA_MARKERS):
                raise ValueError(f"CUDA runtime is forbidden in Vulkan package: {path}")
            artifacts.append(
                {
                    "path": path.name,
                    "size": path.stat().st_size,
                    "sha256": digest(path),
                    "mode": stat.S_IMODE(path.stat().st_mode),
                }
            )
        build_manifest = {
            "schema": 1,
            "platform": args.platform,
            "backend": "vulkan",
            "lux3d_commit": tools["lux3d"]["commit"],
            "candle_commit": tools["lux3d"]["candle"]["commit"],
            "stable_diffusion_cpp_commit": tools["stable_diffusion_cpp"]["commit"],
            "cuda_included": False,
            "artifacts": artifacts,
        }
        (partial / "build-manifest.json").write_text(
            json.dumps(build_manifest, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        partial.chmod(0o755)  # mkdtemp creates 0700; installed users must be able to read generation/
        os.replace(partial, output)
    except Exception:
        shutil.rmtree(partial, ignore_errors=True)
        raise

    print(output)


if __name__ == "__main__":
    main()
