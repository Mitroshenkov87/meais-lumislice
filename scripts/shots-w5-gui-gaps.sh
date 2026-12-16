#!/bin/bash
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
PHASE=${1:-}
[ "$PHASE" = before ] || [ "$PHASE" = after ] || {
    echo "usage: $0 before|after" >&2
    exit 2
}
OUT=${SHOTS_DIR:-/workspace/bots/lumislice/shots-m9}
GUI=${LUMISLICE_GUI:-/workspace/bots/lumislice/target-integrate/debug/lumislice-gui}
WORK=${LUMISLICE_W5_WORK:-/tmp/lumislice-w5-gui-gaps-$PHASE}
MODEL=${LUMISLICE_W5_MODEL:-$ROOT/assets/cube.stl}
for command in Xvfb xdotool ffmpeg ffprobe python3; do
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
printf 'auto_orient_on_import = false\nenglish = false\nadvanced_open = false\n' >"$WORK/config/lumislice/preferences.toml"
if [ "$PHASE" = before ]; then
    STEPS='w 2;s main;m 1000 600;w 1;s prepare;Z 1200 700 24;w 1;m 1050 640;w 1;s settings;k ctrl+Return;w 25;s preview;z 1200 700 35;w 1;m 1090 430;w 2;s print'
else
    STEPS='w 2;s main;m 1000 530;w 1;s prepare;m 1000 530;w 1;m 1050 500;w 1;s settings;k ctrl+Return;w 25;s preview;m 760 46;w 2;m 1100 360;w 2;s print'
fi
env XDG_CONFIG_HOME="$WORK/config" XDG_DATA_HOME="$WORK/data" XDG_CACHE_HOME="$WORK/cache" \
    REPO_ROOT="$ROOT" LUMISLICE_GUI="$GUI" LUMISLICE_SPLASH_MS=0 BOOT=4 \
    WGPU_BACKEND=${WGPU_BACKEND:-gl} LIBGL_ALWAYS_SOFTWARE=1 DISP="$DISP" \
    LUMISLICE_SHOT_LOG="$WORK/$PHASE" \
    "$ROOT/scripts/screenshot-harness.sh" "$OUT/ru-$PHASE" "$MODEL" "$STEPS"
python3 - "$OUT" "$PHASE" <<'PY'
from pathlib import Path
import sys
out, phase = Path(sys.argv[1]), sys.argv[2]
names = [f"ru-{phase}-{screen}.png" for screen in ("main", "prepare", "settings", "preview", "print")]
manifest = out / "manifest.tsv"
lines = manifest.read_text().splitlines() if manifest.exists() else []
rows = [line for line in lines if line and not line.startswith("language\t")]
rows = [line for line in rows if line.split("\t")[-1] not in names]
rows.extend(f"ru\tw5-{phase}-{name.rsplit('-', 1)[-1][:-4]}\t{name}" for name in names)
manifest.write_text("language\tscenario\tfile\n" + "\n".join(rows) + "\n")
PY
for screen in main prepare settings preview print; do
    image="$OUT/ru-$PHASE-$screen.png"
    [ -f "$image" ] || { echo "missing capture: $image" >&2; exit 1; }
    dimensions=$(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0 "$image")
    [ "$dimensions" = 1280,800 ] || { echo "unexpected dimensions for $image: $dimensions" >&2; exit 1; }
done
printf 'Captured five RU %s screenshots in %s\nRuntime logs: %s\n' "$PHASE" "$OUT" "$WORK"
