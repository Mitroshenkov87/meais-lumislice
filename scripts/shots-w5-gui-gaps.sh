#!/bin/bash
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
OUT=${SHOTS_DIR:-/workspace/bots/lumislice/shots-wave4}
GUI=${LUMISLICE_GUI:-/workspace/bots/lumislice/target-integrate/debug/lumislice-gui}
WORK=${LUMISLICE_W5_WORK:-/tmp/lumislice-w5-gui-gaps}
MODEL=${LUMISLICE_W5_MODEL:-/workspace/bots/lumislice/test-models/scorpion-glam/scorpion-glam.stl}
SLICE_WAIT=${SLICE_WAIT:-180}
for command in Xvfb xdotool ffmpeg ffprobe; do
    command -v "$command" >/dev/null || { echo "missing command: $command" >&2; exit 1; }
done
[ -x "$GUI" ] || { echo "missing debug GUI: $GUI" >&2; exit 1; }
[ -f "$MODEL" ] || { echo "missing model fixture: $MODEL" >&2; exit 1; }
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
rm -rf "$WORK"
mkdir -p "$OUT" "$WORK/config/lumislice" "$WORK/data" "$WORK/cache"
printf 'auto_orient_on_import = false\nenglish = true\nadvanced_open = false\n' >"$WORK/config/lumislice/preferences.toml"
STEPS="w 5;s prepare;m 1100 370;w $SLICE_WAIT;s preview;m 680 20;w 5;s print;m 310 20;w 1;m 340 52;w 10;s command-palette"
env XDG_CONFIG_HOME="$WORK/config" XDG_DATA_HOME="$WORK/data" XDG_CACHE_HOME="$WORK/cache" \
    REPO_ROOT="$ROOT" LUMISLICE_GUI="$GUI" LUMISLICE_SPLASH_MS=0 BOOT=8 \
    WGPU_BACKEND=${WGPU_BACKEND:-gl} LIBGL_ALWAYS_SOFTWARE=1 DISP="$DISP" \
    LUMISLICE_SHOT_LOG="$WORK/final" \
    "$ROOT/scripts/screenshot-harness.sh" "$OUT/en-w5-final" "$MODEL" "$STEPS"
for screen in prepare preview print command-palette; do
    image="$OUT/en-w5-final-$screen.png"
    [ -f "$image" ] || { echo "missing capture: $image" >&2; exit 1; }
    dimensions=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$image")
    [ "$dimensions" = 1280,800 ] || { echo "unexpected dimensions for $image: $dimensions" >&2; exit 1; }
done
printf 'Captured four English screenshots in %s\nRuntime logs: %s\n' "$OUT" "$WORK"
