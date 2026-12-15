#!/bin/bash
# Capture the deterministic M3 mock GUI at 1280x800. No real models or network are used.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
HARNESS="$ROOT/scripts/screenshot-harness.sh"
OUT=${SHOTS_DIR:-/workspace/bots/lumislice/shots-m3}
GUI=${LUMISLICE_GUI:-/workspace/bots/lumislice/target-m3/debug/lumislice-gui}
GEN=${LUMISLICE_GEN:-/workspace/bots/lumislice/target-m3/debug/lumislice-gen}
CONFIG=${LUMISLICE_MOCK_CONFIG:-/tmp/lumislice-m3-shots-config}
PHOTO=${LUMISLICE_MOCK_PHOTO:-/tmp/lumislice-m3-photo.png}
DISP=${DISP:-:94}
export REPO_ROOT="$ROOT" LUMISLICE_GUI="$GUI" LUMISLICE_GEN="$GEN" DISP
export LUMISLICE_SPLASH_MS=0 BOOT=4 WGPU_BACKEND=${WGPU_BACKEND:-gl}
mkdir -p "$OUT"
if [ ! -f "$PHOTO" ]; then
    python3 - "$PHOTO" <<'PY'
import struct, sys, zlib
path = sys.argv[1]
w = h = 256
rows = []
for y in range(h):
    row = bytearray([0])
    for x in range(w):
        inside = (x - 128) ** 2 + (y - 128) ** 2 <= 80 ** 2
        row.extend((190, 110, 210, 255) if inside else (245, 245, 245, 255))
    rows.append(bytes(row))
def chunk(kind, data):
    return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data) & 0xffffffff)
with open(path, 'wb') as output:
    output.write(b'\x89PNG\r\n\x1a\n')
    output.write(chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0)))
    output.write(chunk(b'IDAT', zlib.compress(b''.join(rows))))
    output.write(chunk(b'IEND', b''))
PY
fi
if [ "${RESET:-1}" = 1 ]; then rm -rf "$CONFIG"; fi
mkdir -p "$CONFIG"
run_case() {
    local name=$1 config=$2 steps=$3
    shift 3
    echo "capture $name"
    env XDG_CONFIG_HOME="$config" LUMISLICE_MOCK_PHOTO="$PHOTO" "$@" \
        "$HARNESS" "$OUT/$name" "$ROOT/assets/cube.stl" "$steps"
}
SCENARIOS=${SCENARIOS:-sources download stages cancel error crash manager}
for scenario in $SCENARIOS; do
    case $scenario in
        sources)
            run_case ru-photo "$CONFIG" 'w 2;s form' LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_OPEN=photo
            run_case en-photo "$CONFIG" 'w 2;s form' LUMISLICE_MOCK_LANG=en LUMISLICE_MOCK_OPEN=photo
            run_case ru-text "$CONFIG" 'w 1;m 300 145;k ctrl+a;u Фигурка маленького дракона на подставке;w 1;s form' LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_OPEN=text
            run_case en-text "$CONFIG" 'w 1;m 300 145;k ctrl+a;u A small dragon figurine on a round base;w 1;s form' LUMISLICE_MOCK_LANG=en LUMISLICE_MOCK_OPEN=text
            ;;
        download)
            run_case 00-first-use "$CONFIG" 'w 2;s download;w 5;s download-progress;w 19;s complete;m 720 31;w 2;s insertion' \
                LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_AUTOSTART=text LUMISLICE_MOCK_DOWNLOAD_DELAY_MS=50 LUMISLICE_MOCK_DELAY_MS=500
            ;;
        stages)
            for stage in create_image remove_background create_model import repair scale hollow drain thickness; do
                run_case "stage-$stage" "$CONFIG" 'w 3;s progress' \
                    LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_AUTOSTART=text LUMISLICE_MOCK_DELAY_MS=100 LUMISLICE_MOCK_STAGE_HOLD="$stage"
            done
            ;;
        cancel)
            run_case 20-cancel "$CONFIG" 'w 2;s running;m 267 438;w 1;s cancelling;w 3;s cancelled' \
                LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_AUTOSTART=photo LUMISLICE_MOCK_DELAY_MS=5000
            ;;
        error)
            ERROR_CONFIG=/tmp/lumislice-m3-error-config
            rm -rf "$ERROR_CONFIG"
            mkdir -p "$ERROR_CONFIG/lumislice/generation"
            cp -a "$CONFIG/lumislice/generation/models" "$ERROR_CONFIG/lumislice/generation/models"
            run_case 30-error "$ERROR_CONFIG" 'w 3;s failed;m 110 488;w 1;s retry;w 5;s complete;m 720 31;w 2;s insertion' \
                LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_AUTOSTART=photo LUMISLICE_MOCK_DELAY_MS=100 \
                LUMISLICE_MOCK_SCENARIO=out_of_memory LUMISLICE_MOCK_FAIL_ONCE=1
            ;;
        crash)
            CRASH_CONFIG=/tmp/lumislice-m3-crash-config
            rm -rf "$CRASH_CONFIG"
            mkdir -p "$CRASH_CONFIG/lumislice/generation"
            cp -a "$CONFIG/lumislice/generation/models" "$CRASH_CONFIG/lumislice/generation/models"
            run_case 35-crash "$CRASH_CONFIG" 'w 3;s failed;m 110 488;w 1;s retry;w 5;s complete' \
                LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_AUTOSTART=photo LUMISLICE_MOCK_DELAY_MS=100 \
                LUMISLICE_MOCK_SCENARIO=crash LUMISLICE_MOCK_FAIL_ONCE=1
            ;;
        manager)
            run_case 40-models "$CONFIG" 'w 2;s manager' LUMISLICE_MOCK_LANG=ru LUMISLICE_MOCK_MODEL_MANAGER=1
            ;;
        *) echo "unknown scenario $scenario" >&2; exit 2;;
    esac
done
for image in "$OUT"/*.png; do
    dimensions=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$image")
    if [ "$dimensions" != "1280,800" ]; then
        echo "unexpected dimensions for $image: $dimensions" >&2
        exit 1
    fi
done
printf 'Captured %s screenshots in %s\n' "$(find "$OUT" -maxdepth 1 -name '*.png' | wc -l)" "$OUT"
