#!/usr/bin/env bash
# Build a Lumislice AppImage.
#
# Usage: make-appimage.sh <version> <gui-binary> <cli-binary> <outdir>
#   version     release version or tag, e.g. v10.11.0
#   gui-binary  built lumislice-gui executable (becomes usr/bin/lumislice)
#   cli-binary  built lumislice CLI executable (becomes usr/bin/lumislice-cli)
#   outdir      directory that receives lumislice-<version>-linux-x86_64.AppImage
#
# LUMISLICE_GENERATION_DIR must name a Linux generation/stage.py directory.
# LUMISLICE_APPIMAGETOOL can select a local appimagetool without a download.
# appimagetool is taken from PATH, or downloaded from the official AppImage
# release page. It is run with --appimage-extract-and-run so FUSE is not needed.
#
# No system libraries are bundled: Vulkan, X11, Wayland, xkbcommon and the GPU
# drivers are loaded from the host at runtime, exactly like the .deb build.
set -euo pipefail

if [[ $# -ne 4 ]]; then
    echo "usage: $0 <version> <gui-binary> <cli-binary> <outdir>" >&2
    exit 2
fi

version="$1"
gui_binary="$2"
cli_binary="$3"
outdir="$4"
generation_dir="${LUMISLICE_GENERATION_DIR:-}"

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_dir="$(cd "${script_dir}/../.." && pwd)"
appimagetool_url="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"

for file in "$gui_binary" "$cli_binary"; do
    if [[ ! -f "$file" ]]; then
        echo "error: binary not found: $file" >&2
        exit 1
    fi
done
if [[ ! -f "${generation_dir}/build-manifest.json" || ! -f "${generation_dir}/lumislice-gen-vulkan" || ! -f "${generation_dir}/sd-cli" ]]; then
    echo "error: set LUMISLICE_GENERATION_DIR to a complete Linux generation/stage.py directory" >&2
    exit 1
fi

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
work="$(mktemp -d "${TMPDIR:-/tmp}/lumislice-appimage.XXXXXX")"
trap 'rm -rf "$work"' EXIT
appdir="${work}/Lumislice.AppDir"

install -d "${appdir}/usr/bin" \
    "${appdir}/usr/share/applications" \
    "${appdir}/usr/share/metainfo" \
    "${appdir}/usr/share/mime/packages" \
    "${appdir}/usr/share/lumislice/samples" \
    "${appdir}/usr/share/doc/lumislice" \
    "${appdir}/usr/lib/lumislice"

install -m 0755 "$gui_binary" "${appdir}/usr/bin/lumislice"
install -m 0755 "$cli_binary" "${appdir}/usr/bin/lumislice-cli"
for binary in "${appdir}/usr/bin/lumislice" "${appdir}/usr/bin/lumislice-cli"; do
    if [[ "$(head -c 4 "$binary")" == $'\x7fELF' ]]; then
        strip --strip-unneeded "$binary"
    fi
done

install -m 0644 "${script_dir}/lumislice.desktop" "${appdir}/lumislice.desktop"
install -m 0644 "${script_dir}/lumislice.desktop" "${appdir}/usr/share/applications/lumislice.desktop"
install -m 0644 "${script_dir}/lumislice.metainfo.xml" "${appdir}/usr/share/metainfo/lumislice.appdata.xml"
install -m 0644 "${script_dir}/lumislice-mime.xml" "${appdir}/usr/share/mime/packages/lumislice.xml"
install -m 0644 "${repo_dir}/assets/branding/lumislice-icon-256.png" "${appdir}/lumislice.png"
ln -s lumislice.png "${appdir}/.DirIcon"
for size in 64 256 512; do
    icon_dir="${appdir}/usr/share/icons/hicolor/${size}x${size}/apps"
    install -d "$icon_dir"
    install -m 0644 "${repo_dir}/assets/branding/lumislice-icon-${size}.png" "${icon_dir}/lumislice.png"
done
install -m 0644 "${repo_dir}/assets/cube.stl" "${repo_dir}/assets/overhang.stl" "${repo_dir}/assets/scorpion-girl-1to20.stl" \
    "${appdir}/usr/share/lumislice/samples/"
install -m 0644 "${repo_dir}/LICENSE-MIT" "${repo_dir}/LICENSE-APACHE" \
    "${appdir}/usr/share/doc/lumislice/"
cp -R "$generation_dir" "${appdir}/usr/lib/lumislice/generation"

cat >"${appdir}/AppRun" <<'EOF'
#!/bin/sh
# Run the CLI with `lumislice.AppImage --cli ...`; anything else starts the app.
here="$(dirname "$(readlink -f "$0")")"
if [ "${1:-}" = "--cli" ]; then
    shift
    exec "$here/usr/bin/lumislice-cli" "$@"
fi
exec "$here/usr/bin/lumislice" "$@"
EOF
chmod 0755 "${appdir}/AppRun"

appimagetool_args=()
if [[ -n "${LUMISLICE_APPIMAGETOOL:-}" ]]; then
    appimagetool="$LUMISLICE_APPIMAGETOOL"
elif command -v appimagetool >/dev/null; then
    appimagetool="$(command -v appimagetool)"
    # An appimagetool AppImage on PATH honours this instead of the CLI flag.
    export APPIMAGE_EXTRACT_AND_RUN=1
else
    appimagetool="${work}/appimagetool-x86_64.AppImage"
    echo "Downloading appimagetool from ${appimagetool_url}"
    curl --fail --location --silent --show-error --retry 3 -o "$appimagetool" "$appimagetool_url"
    chmod +x "$appimagetool"
    appimagetool_args+=(--appimage-extract-and-run)
fi

output="${outdir}/lumislice-${version}-linux-x86_64.AppImage"
ARCH=x86_64 VERSION="$version" "$appimagetool" "${appimagetool_args[@]}" --no-appstream "$appdir" "$output"
echo "$output"
