# Changelog

All notable changes to Lumislice are recorded here.

## Unreleased

### Print and workflow parity

- Added persistent custom resin profiles and an editor for exposure, motion, density, and material cost.
- Language, panel layout, printer/resin selection, print settings, hollowing, supports, and analysis preferences now persist across restarts.
- Anti-aliasing level now controls a real subpixel sampling grid and produces matching grayscale output in the GUI and both headless front ends. CBDDLP remains limited to binary layers and reports unsupported advanced motion instead of dropping it.
- Added variable layer heights, per-layer exposure/PWM edits, light PWM, rest delays, and two-stage motion. These settings reach sliced layers, print estimates, CTB v4/v5, and Anycubic archive output.
- Added exposure calibration job generation with per-exposure native files and a JSON manifest.
- Added an explicit HTTP JSON v1 printer interface with discovery, upload, and monitoring, available only for declared compatible printers. Local protocol mocks cover the network behavior; physical-printer validation is not claimed.
- Extracted a shared headless workflow crate. The standalone CLI and GUI headless mode now use the same STL/OBJ/3MF/project import, scene preparation, slicing, settings, and export pipeline, with advanced CLI options and output-format controls.

## 10.11 — 2026-12-10

First stable release.

### Slicing and export

- Slice STL, 3MF and OBJ models into printer files: CTB v4, encrypted CTB v5, CBDDLP, and the Anycubic archive formats (`pm4u`, `pm7`, `pm7m`, `pwsz`, `pp1`, `pp1m`).
- CTB v4 files carry real preview thumbnails (small 200×125, large 400×300).
- Built-in database of 198 printers from 25 vendors, plus custom printer profiles.
- Layers are stored compressed (lossless run-length encoding) in memory, and slicing runs in parallel. The window no longer appears frozen during slicing: the full bonus model at 0.05 mm slices in the desktop app in about 20 seconds.

### Models and supports

- 3D editing: move, rotate, scale, lay flat, fit to plate, several models in one scene, duplicate, undo and redo.
- Auto-orientation: new models are oriented when opened (*View → Auto-orient on import*, can be turned off), an **Auto-orient** button re-runs it, and the desktop app's headless (no-window) mode accepts `--auto-orient`.
- Hollowing with a chosen wall thickness and automatic drain holes.
- Automatic supports (light, medium, heavy profiles) and manual support points that can be added, dragged and removed; overhang and island highlighting. Automatic supports are generated for the rotated model as it stands on the plate.

### Interface

- English and Russian interface (*View → Interface language*), dark theme.
- Layer view with a plain-language caption and a small 3D view that marks where the current layer sits.
- Print estimate: print time, resin volume and weight, support volume and cost.
- Editable print settings with printer and resin profiles.
- Projects (`.lmsproj`) save and reopen the whole scene, with recent files.
- Command-line slicer `lumislice-cli` for scripts and batch jobs.

### Downloads and documentation

- Release packages built by GitHub Actions: Windows installer, Windows portable zip, Linux AppImage, Debian/Ubuntu `.deb` and Linux `tar.gz`, with `SHA256SUMS.txt`.
- [Website](https://mitroshenkov87.github.io/lumislice/) with download, install guide and screenshots, in English and Russian.
- Bonus sample: the scorpion-girl 1:20 STL, bundled in the packages and attached to the release.

### Known issues

- Auto supports are too dense on detailed figures (about 700 on the bonus model) and can hide the model in the 3D view.
- Choosing the Light support profile in the GUI does not apply; supports stay Medium.
- Auto-orientation may leave a standing figure upright when a 30–45° tilt would print better; rotate manually if needed.
- The Windows installer is built and tested in CI but not yet confirmed on a physical Windows PC.
