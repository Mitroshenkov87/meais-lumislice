#!/usr/bin/env bash
# Build a portable Lumislice archive.
#
# Usage: package-portable.sh <version> <linux|windows> <gui-binary> <cli-binary> <outdir>
#   linux   -> <outdir>/meais-lumislice-<version>-linux-x86_64.tar.gz
#   windows -> <outdir>/meais-lumislice-<version>-windows-x86_64.zip
#
# Archive layout (one top-level directory named like the archive):
#   lumislice[.exe]        desktop application
#   lumislice-cli[.exe]    command-line tool
#   samples/               cube.stl, overhang.stl, scorpion-girl-1to20.stl
#   generation/            Vulkan sidecars, MDL manifests and third-party notices
#   LICENSE-MIT, LICENSE-APACHE
#
# LUMISLICE_GENERATION_DIR must name a directory produced by generation/stage.py.
# The zip is created with 7z when available (Windows runners), otherwise with
# zip or Python's zipfile module.
set -euo pipefail

if [[ $# -ne 5 ]]; then
    echo "usage: $0 <version> <linux|windows> <gui-binary> <cli-binary> <outdir>" >&2
    exit 2
fi

version="$1"
os="$2"
gui_binary="$3"
cli_binary="$4"
outdir="$5"
generation_dir="${LUMISLICE_GENERATION_DIR:-}"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_dir="$(cd "${script_dir}/.." && pwd)"

case "$os" in
    linux) exe="" ;;
    windows) exe=".exe" ;;
    *)
        echo "error: unknown os '$os' (expected linux or windows)" >&2
        exit 2
        ;;
esac

for file in "$gui_binary" "$cli_binary"; do
    if [[ ! -f "$file" ]]; then
        echo "error: binary not found: $file" >&2
        exit 1
    fi
done
if [[ ! -f "${generation_dir}/build-manifest.json" || ! -f "${generation_dir}/lumislice-gen-vulkan${exe}" || ! -f "${generation_dir}/sd-cli${exe}" ]]; then
    echo "error: set LUMISLICE_GENERATION_DIR to a complete ${os} generation/stage.py directory" >&2
    exit 1
fi

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/lumislice-portable.XXXXXX")"
trap 'rm -rf "$work"' EXIT

name="meais-lumislice-${version}-${os}-x86_64"
stage="${work}/${name}"
mkdir -p "${stage}/samples"
cp "$gui_binary" "${stage}/lumislice${exe}"
cp "$cli_binary" "${stage}/lumislice-cli${exe}"
chmod 0755 "${stage}/lumislice${exe}" "${stage}/lumislice-cli${exe}"
cp "${repo_dir}/assets/cube.stl" "${repo_dir}/assets/overhang.stl" "${repo_dir}/assets/scorpion-girl-1to20.stl" "${stage}/samples/"
cp "${repo_dir}/LICENSE-MIT" "${repo_dir}/LICENSE-APACHE" "${stage}/"
cp -R "$generation_dir" "${stage}/generation"

if [[ "$os" == linux ]]; then
    archive="${outdir}/${name}.tar.gz"
    rm -f "$archive"
    tar -C "$work" --owner=0 --group=0 --numeric-owner -czf "$archive" "$name"
else
    archive="${outdir}/${name}.zip"
    rm -f "$archive"
    if command -v 7z >/dev/null; then
        (cd "$work" && 7z a -tzip -mx=9 "$archive" "$name" >/dev/null)
    elif command -v zip >/dev/null; then
        (cd "$work" && zip -qr9 "$archive" "$name")
    elif command -v python3 >/dev/null; then
        (cd "$work" && python3 -I -m zipfile -c "$archive" "$name")
    else
        echo "error: none of 7z, zip or python3 is available" >&2
        exit 1
    fi
fi

echo "$archive"
