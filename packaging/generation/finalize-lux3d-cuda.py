#!/usr/bin/env python3
import argparse
import hashlib
import json
from pathlib import Path

EXPECTED = (
    "lumislice-gen-cuda.exe",
    "cudart64_12.dll",
    "cublas64_12.dll",
    "cublasLt64_12.dll",
    "curand64_10.dll",
)


def parse_args():
    parser = argparse.ArgumentParser(
        description="Create installable MDL metadata for a built Lux3D CUDA pack."
    )
    parser.add_argument("--pack-dir", type=Path, required=True)
    parser.add_argument("--release-url", required=True)
    parser.add_argument("--output", type=Path, required=True)
    return parser.parse_args()


def digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            hasher.update(block)
    return hasher.hexdigest()


def main():
    args = parse_args()
    if not args.release_url.startswith("https://") or args.release_url.endswith("/"):
        raise ValueError("--release-url must be an HTTPS release directory without a trailing slash")
    root = Path(__file__).resolve().parent
    tools = json.loads((root / "manifests" / "tools.json").read_text())
    pack_dir = args.pack_dir.resolve()
    actual = sorted(path.name for path in pack_dir.iterdir())
    if actual != sorted(EXPECTED):
        raise ValueError(f"CUDA pack must contain exactly: {', '.join(EXPECTED)}")

    files = []
    for name in EXPECTED:
        path = pack_dir / name
        if path.is_symlink() or path.stat().st_size == 0:
            raise ValueError(f"regular nonempty file required: {path}")
        with path.open("rb") as source:
            if source.read(2) != b"MZ":
                raise ValueError(f"Windows PE binary required: {path}")
        files.append(
            {
                "path": name,
                "size": path.stat().st_size,
                "sha256": digest(path),
                "mirrors": [{"source": "url", "url": f"{args.release_url}/{name}"}],
            }
        )

    document = {
        "schema": 1,
        "id": "lux3d-cuda12-e099134",
        "label": "Lux3D CUDA 12.6 (e099134)",
        "app": "lumislice",
        "runtimes": ["lux3d"],
        "models": [
            {
                "id": "lux3d-cuda12-e099134",
                "label": "Lux3D CUDA 12.6 (e099134)",
                "purpose": "runtime.engine",
                "runtime_engine": "lux3d",
                "group": "generation-cuda",
                "optional": True,
                "on_demand": True,
                "vram_tier": "16gb",
                "version": tools["lux3d"]["commit"],
                "candle_revision": tools["lux3d"]["candle"]["commit"],
                "license": "Apache-2.0",
                "cuda_toolkit_build": "12.6.0",
                "cuda_compute_cap": "89",
                "files": files,
            }
        ],
    }
    args.output.write_text(
        json.dumps(document, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(args.output)


if __name__ == "__main__":
    main()
