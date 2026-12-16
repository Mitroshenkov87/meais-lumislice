#!/usr/bin/env bash
# Build a Debian package for Lumislice.
#
# Usage: make-deb.sh <version> <gui-binary> <cli-binary> <outdir>
#   version     release version or tag, e.g. v10.11.0
#   gui-binary  built lumislice-gui executable (installed as /usr/bin/lumislice)
#   cli-binary  built lumislice CLI executable (installed as /usr/bin/lumislice-cli)
#   outdir      directory that receives lumislice_<debversion>_amd64.deb
#
# LUMISLICE_GENERATION_DIR must name a Linux generation/stage.py directory.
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

# v10.11.0 -> 10.11.0; v10.12.0-rc.1 -> 10.12.0~rc.1 (so pre-releases sort before the final release)
deb_version="${version#v}"
deb_version="${deb_version//-/\~}"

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
work="$(mktemp -d "${TMPDIR:-/tmp}/lumislice-deb.XXXXXX")"
trap 'rm -rf "$work"' EXIT
root="${work}/root"

install -d "${root}/DEBIAN" \
    "${root}/usr/bin" \
    "${root}/usr/share/applications" \
    "${root}/usr/share/mime/packages" \
    "${root}/usr/share/metainfo" \
    "${root}/usr/share/lumislice/samples" \
    "${root}/usr/share/doc/lumislice" \
    "${root}/usr/lib/lumislice"

install -m 0755 "$gui_binary" "${root}/usr/bin/lumislice"
install -m 0755 "$cli_binary" "${root}/usr/bin/lumislice-cli"
for binary in "${root}/usr/bin/lumislice" "${root}/usr/bin/lumislice-cli"; do
    # Test runs may pass shell scripts instead of ELF files; only strip real executables.
    if [[ "$(head -c 4 "$binary")" == $'\x7fELF' ]]; then
        strip --strip-unneeded "$binary"
    fi
done

install -m 0644 "${script_dir}/lumislice.desktop" "${root}/usr/share/applications/lumislice.desktop"
install -m 0644 "${script_dir}/lumislice-mime.xml" "${root}/usr/share/mime/packages/lumislice.xml"
install -m 0644 "${script_dir}/lumislice.metainfo.xml" "${root}/usr/share/metainfo/lumislice.metainfo.xml"
for size in 64 256 512; do
    icon_dir="${root}/usr/share/icons/hicolor/${size}x${size}/apps"
    install -d "$icon_dir"
    install -m 0644 "${repo_dir}/assets/branding/lumislice-icon-${size}.png" "${icon_dir}/lumislice.png"
done
install -m 0644 "${repo_dir}/assets/cube.stl" "${repo_dir}/assets/overhang.stl" "${repo_dir}/assets/scorpion-girl-1to20.stl" \
    "${root}/usr/share/lumislice/samples/"
install -m 0644 "${repo_dir}/LICENSE-MIT" "${repo_dir}/LICENSE-APACHE" \
    "${root}/usr/share/doc/lumislice/"
cp -R "$generation_dir" "${root}/usr/lib/lumislice/generation"

{
    cat <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: MEAIS Lumislice
Upstream-Contact: Lumislice contributors
Source: https://github.com/Mitroshenkov87/meais-lumislice

Files: *
Copyright: Lumislice contributors
License: MIT or Apache-2.0
 Lumislice is dual-licensed under the MIT license and the Apache License,
 Version 2.0, at your option. The full license texts are installed as
 /usr/share/doc/lumislice/LICENSE-MIT and
 /usr/share/doc/lumislice/LICENSE-APACHE and reproduced below.

Files: usr/lib/lumislice/generation/lumislice-gen-vulkan
Copyright: 2026 FerrisMind
License: Apache-2.0

Files: usr/lib/lumislice/generation/sd-cli
Copyright: 2023 leejet
License: MIT

Files: usr/lib/lumislice/generation/manifests/* usr/lib/lumislice/generation/licenses/*
Copyright: Lumislice contributors and the generation component authors
License: MIT or Apache-2.0
 Additional upstream copyright and licence notices are installed beside these
 files in licenses/NOTICES.txt and the component-specific licence texts.

License: MIT
EOF
    sed -e 's/^$/./' -e 's/^/ /' "${repo_dir}/LICENSE-MIT"
    printf '\nLicense: Apache-2.0\n'
    sed -e 's/^$/./' -e 's/^/ /' "${repo_dir}/LICENSE-APACHE"
} >"${root}/usr/share/doc/lumislice/copyright"
chmod 0644 "${root}/usr/share/doc/lumislice/copyright"

installed_size="$(du -sk --exclude=DEBIAN "$root" | cut -f1)"

cat >"${root}/DEBIAN/control" <<EOF
Package: lumislice
Version: ${deb_version}
Section: graphics
Priority: optional
Architecture: amd64
Installed-Size: ${installed_size}
Depends: libc6 (>= 2.31), libvulkan1
Recommends: mesa-vulkan-drivers, libxkbcommon-x11-0, libwayland-client0, libx11-6, xdg-desktop-portal
Maintainer: Lumislice contributors <noreply@github.com>
Homepage: https://github.com/Mitroshenkov87/meais-lumislice
Description: Resin 3D printer slicer
 Lumislice prepares 3D models for MSLA resin printers: arrange and orient
 models, generate supports, hollow parts, slice them into layers and export
 print files for a wide range of printers.
 .
 The package contains the desktop application (lumislice) and the
 command-line tool (lumislice-cli).
EOF

deb="${outdir}/lumislice_${deb_version}_amd64.deb"
dpkg-deb --root-owner-group -Zxz --build "$root" "$deb"
echo "$deb"
