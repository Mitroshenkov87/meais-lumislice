# Changelog

All notable changes to Lumislice are recorded here.

## Unreleased

### Mock model generation

- Add **Создать модель / Create model** beside model import, with Russian and English photo/text flows, validated image previews, printer-aware height, print preparation, and collapsed quality, seed, wall and drain settings.
- Run deterministic mock image, background removal, reconstruction and preparation stages with cancellation, structured localized errors, retry, persistent cache-keyed artifacts and stale-job recovery. Completed jobs add one undoable model without replacing existing scene models.
- Add **Управление моделями / Manage models** for required-route readiness, resumable mock downloads with bytes, speed and ETA, SHA-256 verification, repair, cancellation, retry, and optional CUDA/runtime packs.
- Extend the screenshot harness with reliable UTF-8 entry and deterministic generation scenarios; capture 1280×800 Russian and English forms, downloads, every stage, cancellation, crash/error retry, model management and scene insertion.
- Use **Создание полости** consistently for hollowing.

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
