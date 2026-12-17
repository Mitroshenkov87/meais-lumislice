#!/bin/bash
# usage: screenshot-harness.sh <prefix> <model> "<steps>"
# steps: m X Y | h X Y | d X1 Y1 X2 Y2 | r X Y DX DY | z X Y N |
#        w N | s NAME | k KEY | kd KEY | ku KEY | t ASCII | u UTF-8 | f
#        Z X Y N scrolls down; lowercase z scrolls up.
#        P X1 Y1 X2 Y2 [X3 Y3 ...] drags a primary-button polyline.
set -u
SCRIPT_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT=${REPO_ROOT:-$(cd "$SCRIPT_DIR/.." && pwd)}
LUMISLICE_GUI=${LUMISLICE_GUI:-$(dirname "$REPO_ROOT")/target-m3/debug/lumislice-gui}
PFX=$1
MODEL=$2
STEPS=$3
D=${DISP:-:77}
WIDTH=${SHOT_WIDTH:-1280}
HEIGHT=${SHOT_HEIGHT:-800}
LOG_PREFIX=${LUMISLICE_SHOT_LOG:-/tmp/lumislice-m3-harness-$$}
mkdir -p "$(dirname "$PFX")"
if [ -z "${WGPU_BACKEND:-}" ]; then
    if [ -f /usr/share/vulkan/icd.d/lvp_icd.json ]; then
        export WGPU_BACKEND=vulkan VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.json
    else
        export WGPU_BACKEND=gl
    fi
fi
export LIBGL_ALWAYS_SOFTWARE=1
Xvfb "$D" -screen 0 "${WIDTH}x${HEIGHT}x24" -ac +extension GLX +render -noreset >"$LOG_PREFIX-xvfb.log" 2>&1 &
XPID=$!
GPID=""
cleanup() {
    if [ -n "$GPID" ]; then kill "$GPID" 2>/dev/null || true; fi
    kill "$XPID" 2>/dev/null || true
}
trap cleanup EXIT
sleep 2
DISPLAY="$D" "$LUMISLICE_GUI" --open "$MODEL" >"$LOG_PREFIX-gui.log" 2>&1 &
GPID=$!
sleep "${BOOT:-4}"
if ! kill -0 "$GPID" 2>/dev/null; then
    tail -30 "$LOG_PREFIX-gui.log"
    exit 1
fi
x() { DISPLAY="$D" xdotool "$@"; }
find_window() {
    local candidate
    for _ in $(seq 1 50); do
        candidate=$(x search --onlyvisible --name Lumislice 2>/dev/null | head -1)
        if [ -n "$candidate" ] && x getwindowgeometry "$candidate" >/dev/null 2>&1; then
            printf '%s\n' "$candidate"
            return 0
        fi
        sleep 0.2
    done
    echo "GUI window did not appear" >&2
    return 1
}
W=$(find_window)
geometry=""
for _ in $(seq 1 20); do
    x windowfocus "$W"
    x windowsize "$W" "$WIDTH" "$HEIGHT"
    x windowmove "$W" 0 0
    sleep 0.2
    geometry=$(x getwindowgeometry "$W" | awk '/Geometry:/ {print $2}')
    [ "$geometry" = "${WIDTH}x${HEIGHT}" ] && break
done
[ "$geometry" = "${WIDTH}x${HEIGHT}" ] || {
    echo "GUI window resize failed: $geometry (expected ${WIDTH}x${HEIGHT})" >&2
    exit 1
}
sleep 1
IFS=';' read -ra ST <<< "$STEPS"
for step in "${ST[@]}"; do
    set -- $step
    case "${1:-}" in
        m) x mousemove "$2" "$3"; sleep 0.4; x click 1;;
        h) x mousemove "$2" "$3";;
        d) x mousemove "$2" "$3" mousedown 1; sleep 0.3; x mousemove "$4" "$5"; sleep 0.3; x mouseup 1;;
        P)
            shift 1
            x mousemove "$1" "$2" mousedown 1
            sleep 0.3
            while [ "$#" -ge 4 ]; do
                shift 2
                x mousemove "$1" "$2"
                sleep 0.3
            done
            x mouseup 1
            ;;
        r) x mousemove "$2" "$3" mousedown 3; sleep 0.3; x mousemove_relative --sync -- "$4" "$5"; sleep 0.3; x mouseup 3;;
        z) x mousemove "$2" "$3"; for _ in $(seq "$4"); do x click 4; sleep 0.15; done;;
        Z) x mousemove "$2" "$3"; for _ in $(seq "$4"); do x click 5; sleep 0.15; done;;
        w) sleep "$2";;
        s) ffmpeg -loglevel error -y -f x11grab -video_size "${WIDTH}x${HEIGHT}" -i "$D" -frames:v 1 "${PFX}-$2.png";;
        f) W=$(find_window); x windowfocus "$W";;
        k) x key "$2";;
        kd) x keydown "$2";;
        ku) x keyup "$2";;
        t) x type --clearmodifiers --delay 80 -- "$2";;
        u) x type --clearmodifiers --delay 200 -- "${step#u }";;
        *) echo "unknown screenshot step: $step" >&2; exit 2;;
    esac
done
