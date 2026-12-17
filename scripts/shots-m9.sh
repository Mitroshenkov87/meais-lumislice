#!/bin/bash
# Capture M9 parity workflows with deterministic local models, catalog and portal mocks.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
HARNESS="$ROOT/scripts/screenshot-harness.sh"
OUT=${SHOTS_DIR:-/workspace/bots/lumislice/shots-m9}
GUI=${LUMISLICE_GUI:-${CARGO_TARGET_DIR:-/workspace/bots/lumislice/target-integrate}/debug/lumislice-gui}
WORK=${LUMISLICE_M9_WORK:-/tmp/lumislice-m9-work}
RUNTIME=/tmp/lumislice-m9-runtime-$$
MODEL=${LUMISLICE_M9_MODEL:-/workspace/bots/lumislice/test-models/scorpion-glam/scorpion-glam.stl}
LANGS=${LANGS:-en}
SCENARIOS=${SCENARIOS:-base repair print_layers collisions}

for command in Xvfb xdotool ffmpeg ffprobe python3 dbus-daemon; do
    command -v "$command" >/dev/null || { echo "missing command: $command" >&2; exit 1; }
done
[ -x "$GUI" ] || { echo "missing debug GUI: $GUI" >&2; exit 1; }
[ -f "$MODEL" ] || { echo "missing model fixture: $MODEL" >&2; exit 1; }
python3 -c 'from gi.repository import Gio, GLib' 2>/dev/null || {
    echo "Python GI/Gio is required for the isolated file-portal mock" >&2
    exit 1
}

DISP=${DISP:-}
if [ -z "$DISP" ]; then
    for number in $(seq 90 220); do
        if [ ! -S "/tmp/.X11-unix/X$number" ] && [ ! -e "/tmp/.X${number}-lock" ]; then
            DISP=:$number
            break
        fi
    done
fi
[ -n "$DISP" ] || { echo "no free X display" >&2; exit 1; }
export DISP REPO_ROOT="$ROOT" LUMISLICE_GUI="$GUI"
export LUMISLICE_SPLASH_MS=0 BOOT=4 WGPU_BACKEND=${WGPU_BACKEND:-gl}
export LIBGL_ALWAYS_SOFTWARE=1

if [ "${RESET:-1}" = 1 ]; then
    rm -rf "$WORK"
fi
mkdir -p "$OUT" "$WORK" "$RUNTIME/mdl"
cp "$ROOT/crates/lumislice-mdl/data/model-index.json" "$RUNTIME/mdl/model-index.json"
cp "$ROOT/crates/lumislice-mdl/data/model-index.json.sig" "$RUNTIME/mdl/model-index.json.sig"

python3 - "$WORK/mask64.png" <<'PY'
import struct, sys, zlib
path = sys.argv[1]
w = h = 64
rows = []
for y in range(h):
    row = bytearray([0])
    for x in range(w):
        value = 255 if x >= 32 else 0
        if 40 <= x < 52 and 20 <= y < 32:
            value = 0
        row.extend((value, value, value, 255))
    rows.append(bytes(row))
def chunk(kind, data):
    return struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data) & 0xffffffff)
with open(path, 'wb') as output:
    output.write(b'\x89PNG\r\n\x1a\n')
    output.write(chunk(b'IHDR', struct.pack('>IIBBBBB', w, h, 8, 6, 0, 0, 0)))
    output.write(chunk(b'IDAT', zlib.compress(b''.join(rows))))
    output.write(chunk(b'IEND', b''))
PY

cat >"$RUNTIME/portal.py" <<'PY'
import os
from pathlib import Path
from gi.repository import Gio, GLib
ROOT = Path(os.environ["LUMISLICE_M9_PORTAL_ROOT"])
NODE = """
<node>
  <interface name='org.freedesktop.portal.FileChooser'>
    <method name='OpenFile'>
      <arg type='s' name='parent_window' direction='in'/>
      <arg type='s' name='title' direction='in'/>
      <arg type='a{sv}' name='options' direction='in'/>
      <arg type='o' name='handle' direction='out'/>
    </method>
    <method name='SaveFile'>
      <arg type='s' name='parent_window' direction='in'/>
      <arg type='s' name='title' direction='in'/>
      <arg type='a{sv}' name='options' direction='in'/>
      <arg type='o' name='handle' direction='out'/>
    </method>
  </interface>
</node>
"""
info = Gio.DBusNodeInfo.new_for_xml(NODE)
connection = Gio.bus_get_sync(Gio.BusType.SESSION, None)
counter = 0

def target(kind):
    return (ROOT / kind).read_text().strip()

def call(_connection, sender, _path, _interface, method, params, invocation):
    global counter
    counter += 1
    handle = f"/org/freedesktop/portal/desktop/request/mock/{counter}"
    _parent, title, options = params.unpack()
    kind = "target-save" if method == "SaveFile" else "target-open"
    if options.get("directory", False):
        kind = "target-folder"
    chosen = Path(target(kind))
    chosen.parent.mkdir(parents=True, exist_ok=True)
    if method != "SaveFile" and not chosen.exists():
        raise RuntimeError(f"portal target does not exist: {chosen}")
    uri = chosen.resolve().as_uri()
    with (ROOT / "portal.log").open("a") as log:
        log.write(f"{method} title={title!r} options={options!r} uri={uri}\n")
    def respond():
        connection.emit_signal(
            sender, handle, "org.freedesktop.portal.Request", "Response",
            GLib.Variant("(ua{sv})", (0, {"uris": GLib.Variant("as", [uri])})),
        )
        return False
    GLib.timeout_add(150, respond)
    invocation.return_value(GLib.Variant("(o)", (handle,)))

connection.register_object(
    "/org/freedesktop/portal/desktop", info.interfaces[0], call, None, None
)
Gio.bus_own_name_on_connection(
    connection, "org.freedesktop.portal.Desktop", Gio.BusNameOwnerFlags.NONE, None, None
)
GLib.MainLoop().run()
PY

export DBUS_SESSION_BUS_ADDRESS=unix:path=$RUNTIME/bus
export LUMISLICE_M9_MDL_DIR="$RUNTIME/mdl" LUMISLICE_M9_PORT_FILE="$RUNTIME/http-port"
dbus-daemon --session --address="$DBUS_SESSION_BUS_ADDRESS" --nofork >"$RUNTIME/dbus.log" 2>&1 &
DBUS_PID=$!
LUMISLICE_M9_PORTAL_ROOT="$RUNTIME" python3 "$RUNTIME/portal.py" >"$RUNTIME/portal-stderr.log" 2>&1 &
PORTAL_PID=$!
python3 -c 'import http.server, os; os.chdir(os.environ["LUMISLICE_M9_MDL_DIR"]); server=http.server.ThreadingHTTPServer(("127.0.0.1",0),http.server.SimpleHTTPRequestHandler); open(os.environ["LUMISLICE_M9_PORT_FILE"],"w").write(str(server.server_port)); server.serve_forever()' >"$RUNTIME/http.log" 2>&1 &
HTTP_PID=$!
cleanup() {
    kill "$HTTP_PID" "$PORTAL_PID" "$DBUS_PID" 2>/dev/null || true
    wait "$HTTP_PID" "$PORTAL_PID" "$DBUS_PID" 2>/dev/null || true
}
trap cleanup EXIT INT TERM
sleep 2
MDL_PORT=$(cat "$RUNTIME/http-port")
export LUMISLICE_MDL_INDEX_URL="http://127.0.0.1:$MDL_PORT/model-index.json"

if [ ! -f "$OUT/manifest.tsv" ]; then
    printf 'language\tscenario\tfile\n' >"$OUT/manifest.tsv"
fi
PRUNED_SCENARIOS=""

config_for() {
    local language=$1 name=$2 english=false
    local config="$WORK/config-$language-$name"
    [ "$language" = en ] && english=true
    if [ ! -f "$config/lumislice/preferences.toml" ]; then
        mkdir -p "$config/lumislice" "$config/data" "$config/cache"
        printf 'auto_orient_on_import = false\nenglish = %s\nadvanced_open = true\n' "$english" >"$config/lumislice/preferences.toml"
    fi
    printf '%s\n' "$config"
}

set_targets() {
    printf '%s\n' "$1" >"$RUNTIME/target-open"
    printf '%s\n' "$2" >"$RUNTIME/target-save"
    printf '%s\n' "$3" >"$RUNTIME/target-folder"
}

run_case() {
    local language=$1 config_name=$2 name=$3 steps=$4 model=${5:-$MODEL}
    local config output
    config=$(config_for "$language" "$config_name")
    output="$OUT/$language-$name"
    case "$PRUNED_SCENARIOS" in
        *"|$language/$name|"*) ;;
        *)
            if [ -f "$OUT/manifest.tsv" ]; then
                awk -F '\t' -v language="$language" -v scenario="$name" \
                    'NR == 1 || $1 != language || $2 != scenario' \
                    "$OUT/manifest.tsv" >"$RUNTIME/manifest.tsv"
                mv "$RUNTIME/manifest.tsv" "$OUT/manifest.tsv"
            fi
            PRUNED_SCENARIOS="${PRUNED_SCENARIOS}|$language/$name|"
            ;;
    esac
    echo "capture $language/$name on $DISP"
    env XDG_CONFIG_HOME="$config" XDG_DATA_HOME="$config/data" XDG_CACHE_HOME="$config/cache" \
        LUMISLICE_MOCK_LANG="$language" LUMISLICE_SHOT_LOG="$RUNTIME/$language-$name" \
        "$HARNESS" "$output" "$model" "$steps"
    local shot
    while IFS= read -r shot; do
        [ -f "$OUT/$language-$name-$shot.png" ] || {
            echo "missing capture: $OUT/$language-$name-$shot.png" >&2
            exit 1
        }
        dimensions=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$OUT/$language-$name-$shot.png")
        expected_dimensions="${SHOT_WIDTH:-1280},${SHOT_HEIGHT:-800}"
        [ "$dimensions" = "$expected_dimensions" ] || {
            echo "unexpected dimensions for $OUT/$language-$name-$shot.png: $dimensions" >&2
            exit 1
        }
        printf '%s\t%s\t%s\n' "$language" "$name" "$language-$name-$shot.png" >>"$OUT/manifest.tsv"
    done < <(printf '%s\n' "$steps" | tr ';' '\n' | awk '$1 == "s" {print $2}')
}

has_scenario() {
    printf ' %s \n' "$SCENARIOS" | grep -q " $1 "
}

validate_native() {
    local language=$1
    local path="$WORK/output-$language/native.cbddlp" report="$OUT/$language-native-inspection.json"
    python3 - "$path" "$report" <<'PY'
import hashlib, json, struct, sys
path, report = sys.argv[1:]
data = open(path, 'rb').read()
magic, version = struct.unpack_from('<II', data, 0)
width, height = struct.unpack_from('<II', data, 0x30)
table_offset, layer_count = struct.unpack_from('<II', data, 0x3c)
assert magic == 0x12FD0019, hex(magic)
assert version == 2, version
assert (width, height) == (64, 64), (width, height)
assert layer_count >= 2, layer_count
assert table_offset + layer_count * 36 <= len(data)
for index in range(layer_count):
    offset, size = struct.unpack_from('<II', data, table_offset + index * 36 + 12)
    assert size > 0 and offset + size <= len(data), (index, offset, size)
document = {
    'path': path,
    'sha256': hashlib.sha256(data).hexdigest(),
    'bytes': len(data),
    'magic': f'0x{magic:08X}',
    'version': version,
    'layer_count': layer_count,
    'resolution': [width, height],
    'layer_table_offset': table_offset,
    'layer_data_bounds_checked': layer_count,
}
with open(report, 'w') as output:
    json.dump(document, output, indent=2)
print(json.dumps(document))
PY
}

for language in $LANGS; do
    [ "$language" = ru ] || [ "$language" = en ] || { echo "language must be ru or en" >&2; exit 2; }
    mkdir -p "$WORK/output-$language/models"
    NATIVE="$WORK/output-$language/native.cbddlp"
    BATCH="$WORK/output-$language/models"
    set_targets "$WORK/mask64.png" "$NATIVE" "$BATCH"
    LABEL=M9-TAG
    [ "$language" = ru ] && LABEL=М9-МЕТКА

    if has_scenario base; then
        run_case "$language" base 00-main 'w 2;h 700 740;w 1;s main'
    fi
    if has_scenario redesign; then
        REDESIGN_CONFIG=$(config_for "$language" w9-after)
        sed -i 's/advanced_open = true/advanced_open = false/' \
            "$REDESIGN_CONFIG/lumislice/preferences.toml"
        run_case "$language" w9-after after-w9 'w 2;h 700 740;w 1;s prepare;m 620 18;w 2;h 700 740;w 1;s preview;m 740 18;w 2;h 700 740;w 1;s print;m 475 18;w 1;m 367 18;w 2;m 400 45;w 1;m 400 45;w 2;s palette;k Escape;w 1;k Escape;w 1;m 838 790;w 2;s agent'
        run_case "$language" w9-after-advanced after-w9 'w 2;h 700 740;w 1;s advanced'
    fi
    if has_scenario redesign_1920; then
        REDESIGN_CONFIG=$(config_for "$language" w9-after-1920)
        sed -i 's/advanced_open = true/advanced_open = false/' \
            "$REDESIGN_CONFIG/lumislice/preferences.toml"
        run_case "$language" w9-after-1920 after-w9-1920 'w 2;h 900 900;w 1;s prepare'
    fi
    if has_scenario selection; then
        run_case "$language" selection 01-multi-selection 'w 2;s before;m 1025 268;w 2;kd ctrl;m 1010 240;ku ctrl;w 2;h 700 740;w 1;s result'
    fi
    if has_scenario geometry; then
        if [ "$language" = en ]; then
            GEOMETRY_PREFIX='w 2;m 1025 268;w 2;Z 1200 700 12;w 1;m 1100 537;w 2;Z 1200 700 8;w 1;m 1120 370;w 1;m 1040 398;w 1;m 1100 479;w 1'
            GEOMETRY_CUT='m 1045 508' GEOMETRY_SPLIT='m 1190 508' GEOMETRY_UNION='m 1020 397'
        else
            GEOMETRY_PREFIX='w 2;m 1025 268;w 2;Z 1200 700 12;w 1;m 1100 537;w 2;Z 1200 700 8;w 1;m 1120 357;w 1;m 1040 385;w 1;m 1100 467;w 1'
            GEOMETRY_CUT='m 1045 494' GEOMETRY_SPLIT='m 1190 494' GEOMETRY_UNION='m 1020 383'
        fi
        run_case "$language" geometry-cut 02-geometry-cut "${GEOMETRY_PREFIX};s before;${GEOMETRY_CUT};w 6;h 700 740;w 1;s result"
        run_case "$language" geometry-split 03-geometry-split "${GEOMETRY_PREFIX};${GEOMETRY_SPLIT};w 6;h 700 740;w 1;s result"
        run_case "$language" geometry-union 04-geometry-boolean "${GEOMETRY_PREFIX};${GEOMETRY_UNION};w 6;h 700 740;w 1;s result"
    fi
    if has_scenario labels; then
        run_case "$language" labels 05-tags-text "w 2;Z 1200 700 12;w 1;m 1050 455;w 2;Z 1200 700 8;w 1;m 1100 258;u $LABEL;w 1;s form;m 1100 455;w 8;h 700 740;w 1;s result"
    fi
    if has_scenario repair; then
        if [ "$language" = en ]; then REPAIR_HEADER=1020; else REPAIR_HEADER=1100; fi
        run_case "$language" repair 06-advanced-repair "w 2;Z 1200 700 12;w 1;m $REPAIR_HEADER 564;w 2;Z 1200 700 8;w 1;s form;m 1100 422;w 8;h 700 740;w 1;s result"
    fi
    if has_scenario support_parameters; then
        run_case "$language" support-parameters 07-support-parameters 'w 2;Z 1200 700 12;w 1;m 1035 617;w 2;Z 1200 700 8;w 1;z 1200 300 2;w 2;s contacts;z 1200 300 6;w 2;s structure'
    fi
    if has_scenario support_authoring; then
        AUTHOR_PREFIX='w 2;Z 1200 700 12;w 1;m 1035 617;w 2;Z 1200 700 8;w 1'
        run_case "$language" support-freehand 08-freehand "${AUTHOR_PREFIX};m 1210 562;w 1;m 1200 621;w 1;m 1100 617;w 1;s ready;P 440 520 450 528 460 535;w 3;z 1200 300 8;w 2;h 700 740;w 1;s result"
        run_case "$language" support-contour 09-contour "${AUTHOR_PREFIX};m 1210 562;w 1;m 1200 649;w 1;m 1100 617;w 1;s ready;P 440 520 450 513 465 526 450 540 435 527 440 520;w 4;z 1200 300 8;w 2;h 700 740;w 1;s result"
        run_case "$language" support-two-point 10-two-point "${AUTHOR_PREFIX};m 1210 562;w 1;m 1200 677;w 1;m 1100 617;w 1;s ready;m 440 525;w 1;m 460 535;w 3;z 1200 300 8;w 2;h 700 740;w 1;s result"
        run_case "$language" support-symmetry 11-symmetry "${AUTHOR_PREFIX};m 1210 590;w 1;m 1200 648;w 1;m 1100 617;w 1;s ready;m 450 528;w 3;z 1200 300 8;w 2;h 700 740;w 1;s result"
    fi
    if has_scenario print_layers; then
        if [ "$language" = en ]; then
            run_case "$language" print-layers 12-multi-parameter-area 'w 2;Z 1200 700 12;w 1;m 1040 645;w 2;Z 1200 700 38;w 1;m 895 467;w 1;m 895 663;w 3;h 700 740;w 1;s result'
        else
            run_case "$language" print-layers 12-multi-parameter-area 'w 2;Z 1200 700 12;w 1;m 1040 645;w 2;Z 1200 700 38;w 1;m 855 467;w 1;m 855 663;w 3;h 700 740;w 1;s result'
        fi
    fi
    if has_scenario grayscale; then
        if [ "$language" = en ]; then
            run_case "$language" grayscale 13-grayscale 'w 2;Z 1200 700 12;w 1;m 1040 645;w 2;Z 1200 700 8;w 1;m 1220 763;k ctrl+a;t 16;k Return;m 1160 763;k ctrl+a;t 128;k Return;m 1090 763;k ctrl+a;t 240;k Return;w 1;Z 1200 700 6;w 2;h 700 740;w 1;s result'
        else
            run_case "$language" grayscale 13-grayscale 'w 2;Z 1200 700 12;w 1;m 1040 645;w 2;Z 1200 700 8;w 1;m 1220 763;k ctrl+a;t 16;k Return;m 1140 763;k ctrl+a;t 128;k Return;m 1060 763;k ctrl+a;t 240;k Return;w 1;Z 1200 700 6;w 2;h 700 740;w 1;s result'
        fi
    fi
    if has_scenario mask; then
        set_targets "$WORK/mask64.png" "$NATIVE" "$BATCH"
        run_case "$language" chain 14-custom-mask 'w 2;m 1100 343;w 2;s before;m 300 64;k ctrl+a;t M9_Fixture;m 415 120;k ctrl+a;t 64;k Return;m 355 120;k ctrl+a;t 64;k Return;w 1;m 70 232;w 4;s imported;m 155 232;w 2;s inverted;m 155 232;w 2;d 30 290 75 325;w 2;s painted;m 220 367;w 3;s saved'
    fi
    if has_scenario layers_export; then
        set_targets "$NATIVE" "$NATIVE" "$BATCH"
        rm -f "$NATIVE"
        if [ "$language" = en ]; then
            run_case "$language" chain 15-layer-export 'w 2;k ctrl+Return;w 25;s before;m 218 185;w 1;m 280 520;w 3;s edited;k ctrl+e;w 10;s exported;m 100 185;w 1;m 130 213;w 5;s reference'
        else
            run_case "$language" chain 15-layer-export 'w 2;k ctrl+Return;w 25;s before;m 218 185;w 1;m 280 520;w 3;s edited;k ctrl+e;w 10;s exported;m 100 185;w 1;m 130 241;w 5;s reference'
        fi
        validate_native "$language"
        set_targets "$NATIVE" "$NATIVE" "$BATCH"
        run_case "$language" chain 16-native-inspection 'w 3;h 700 740;w 1;s reopened' "$NATIVE"
    fi
    if has_scenario output_format; then
        BASE_CONFIG=$(config_for "$language" base)
        ALT_CONFIG=$(config_for "$language" output-format)
        cp "$BASE_CONFIG/lumislice/preferences.toml" "$ALT_CONFIG/lumislice/preferences.toml"
        python3 - "$ALT_CONFIG/lumislice/preferences.toml" <<'PY'
import sys
path = sys.argv[1]
lines = open(path).read().splitlines()
output = []
for line in lines:
    if line.startswith('printer_id = '):
        line = 'printer_id = "elegoo-mars"'
    elif line.startswith('output_format = '):
        continue
    output.append(line)
open(path, 'w').write('\n'.join(output) + '\n')
PY
        run_case "$language" output-format 17-output-formats 'w 2;s declared;m 1120 402;w 2;s choices;m 1120 458;w 3;h 700 740;w 1;s alternate'
    fi
    if has_scenario batch_export; then
        set_targets "$NATIVE" "$NATIVE" "$BATCH"
        run_case "$language" chain 18-batch-export 'w 2;m 1025 268;w 2;m 174 12;w 1;m 270 250;w 3;s dialog;m 550 167;w 3;s folder;m 110 222;w 25;s result'
        python3 - "$BATCH" <<'PY'
import glob, struct, sys
files = sorted(glob.glob(sys.argv[1] + '/*.cbddlp'))
assert len(files) == 2, files
for path in files:
    data = open(path, 'rb').read(0x70)
    assert struct.unpack_from('<I', data, 0)[0] == 0x12FD0019, path
    assert struct.unpack_from('<II', data, 0x30) == (64, 64), path
print('batch native exports:', files)
PY
    fi
    if has_scenario collisions; then
        run_case "$language" collisions 19-collisions-measurement 'w 2;m 1025 268;w 2;Z 1200 700 12;w 1;m 1070 672;w 2;Z 1200 700 8;w 1;m 1100 635;w 10;s collision;m 1220 725;w 1;m 1190 635;w 1;m 475 507;w 1;m 475 528;w 3;Z 1200 700 5;w 2;h 700 740;w 1;s measurement'
    fi
    if has_scenario personalization; then
        run_case "$language" personalization 20-viewport-personalization 'w 2;Z 1200 700 12;w 1;m 1070 699;w 2;Z 1200 700 8;w 1;s before;m 1255 560;w 1;m 1050 530;w 1;m 1240 255;w 2;m 1255 560;w 1;m 1255 587;w 1;m 1255 615;k ctrl+a;t 25;k Return;m 1180 671;w 3;h 700 740;w 1;s after'
    fi
    if has_scenario platforms; then
        run_case "$language" platforms 21-platforms 'w 2;s before;m 300 42;w 4;h 700 740;w 1;s duplicated'
    fi
    if has_scenario mdl; then
        set_targets "$RUNTIME/mdl/model-index.json" "$NATIVE" "$BATCH"
        run_case "$language" mdl 22-signed-mdl 'w 2;m 1060 210;w 3;s before;m 290 140;w 5;s imported;Z 500 600 8;w 3;s catalog'
    fi
done

if command -v tesseract >/dev/null; then
    if [ -f "$OUT/ru-00-main-main.png" ]; then
        tesseract "$OUT/ru-00-main-main.png" "$RUNTIME/ru-main" -l rus 2>/dev/null
        grep -q 'уголь' "$RUNTIME/ru-main.txt" || { echo 'Russian Тёмный уголь theme label was not detected' >&2; exit 1; }
    fi
    if [ -f "$OUT/en-00-main-main.png" ]; then
        tesseract "$OUT/en-00-main-main.png" "$RUNTIME/en-main" -l eng 2>/dev/null
        grep -q 'Dark Charcoal' "$RUNTIME/en-main.txt" || { echo 'English Dark Charcoal theme label was not detected' >&2; exit 1; }
        grep -q 'File' "$RUNTIME/en-main.txt" || { echo 'English menu was not detected' >&2; exit 1; }
    fi
fi
COUNT=$(find "$OUT" -maxdepth 1 \( -name 'ru-*.png' -o -name 'en-*.png' \) | wc -l)
printf 'Captured %s RU/EN screenshots in %s\nRuntime logs: %s\nNative/config/output fixtures: %s\n' "$COUNT" "$OUT" "$RUNTIME" "$WORK"
