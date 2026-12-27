# Changelog

All notable changes to Lumislice are recorded here.

## 10.13.0 — 2026-12-27

### Fixes

- Fixed slicing that never finished for models with default branch supports: support solids are now combined and rasterized directly instead of through a slow batch Boolean union.
- Fixed a GUI crash in the 3D viewport renderer caused by repeated index-buffer reallocation; the viewport now reuses a persistent, growable buffer.
- Fixed large-mesh hollowing with a conservative voxel inner-offset fallback when the exact offset cannot be built.
- Set the Windows CompanyName metadata of `lumislice-cli.exe` to MEAIS, matching `lumislice.exe`.

### Changes

- Default hollowing infill is now 0%, producing a plain hollow shell with drain holes. An explicit lattice density still works and still reports an error when it is too large.
- Replaced the old screenshots with the current Dark Charcoal set.
- Removed third-party slicer brand mentions from documentation, comments and printer preset notes. File formats, byte layouts and extensions are unchanged.

## 10.12.0 — 2026-12-17

### Release and GPU hardening

- Reject CPU and known software-renderer adapters during GPU slicing setup, prefer high-performance hardware, and search other adapters when the initial choice is software. `--slicer auto` retains automatic multi-threaded CPU fallback; `--slicer gpu` reports an actionable driver error.
- Optimize release binaries with level-3 optimization, thin LTO, one codegen unit, symbol stripping, and no debug information.
- Validate the Windows workflow on Windows Server 2022 with an NVIDIA RTX 3080 10 GB, driver 621.24 in WDDM mode.
- Add Windows GPU setup and installation/usage guides, refresh the English README and website, and publish new preparation, automatic-support, and print/export screenshots.

### M9 GUI integration

- Add declared output-format selection, geometry repair and Boolean/cut/split tools, multi-selection editing, mesh text labels, and shared scene undo/redo.
- Add advanced manual support authoring, per-support settings, adaptive layers, grayscale controls, printer masks, and independent multi-platform background slicing.
- Add layer inspection/editing, prepared-model export, separate-model sliced export, and project v2 persistence for platforms, selections, labels, supports, and masks.
- Add collision and measurement tools, configurable viewport settings, and the expanded MDL catalog/model-management workflow with Russian and English UI text.

### Reference slicer GUI parity

- Add the evidence-mapped `docs/gui-parity.md` checklist with concrete GUI locations, workflow status and remaining feature gaps.
- Add undoable X/Y/Z mirroring with numeric negative scale, correct winding, reflected support positions and mirror-preserving gizmo scaling.
- Reconcile custom resins in `lumislice-workflow`: the GUI editor saves complete exposure, layer, motion, material-cost and currency settings, with rename, select and delete actions; legacy M6/M8 files load through the same library and shared headless path.
- Expose bottom-layer lift height, lift speed and retract speed in the print-settings GUI.
- Migrate earlier M8 preferences into the expanded persistent language, panel, printer/resin and workflow settings. Unsupported printer formats show their blocked extension before slicing and disable the Slice action.
### Print and workflow parity

- Added persistent custom resin profiles and an editor for exposure, motion, density, and material cost.
- Language, panel layout, printer/resin selection, print settings, hollowing, supports, and analysis preferences now persist across restarts.
- Anti-aliasing level now controls a real subpixel sampling grid and produces matching grayscale output in the GUI and both headless front ends. CBDDLP remains limited to AA level 1 and reports unsupported advanced motion instead of dropping it.
- Added signed XY compensation and configurable erode/dilate morphology. These settings are saved in projects, exposed by the GUI and both headless front ends, and applied consistently to sliced layers and estimates.
- Added variable layer heights, per-layer exposure/PWM edits, light PWM, rest delays, and two-stage motion. These settings reach sliced layers, print estimates, CTB v4/v5, and Anycubic archive output.
- Added exposure calibration job generation with per-exposure native files and a JSON manifest.
- Added an explicit HTTP JSON v1 printer interface with discovery, upload, and monitoring, available only for declared compatible printers. Local protocol mocks cover the network behavior; physical-printer validation remains a release gate.
- Extracted a shared headless workflow crate. The standalone CLI and GUI headless mode now use the same STL/OBJ/3MF/GLB/project import, scene preparation, slicing, settings, and export pipeline, with advanced CLI options and output-format controls.

### Native print preparation

- Add deterministic mesh analysis and repair reports, tolerant welding, bounded-hole filling, manifold validation, auto-orientation, target world-Z height scaling, and drain verification.
- Add deterministic CPU BVH wall-thickness sampling with percentiles and world-space violation markers; expose analysis and preparation controls in Russian and English, including the **Hollow** action.
- Export prepared models as STL, OBJ, or 3MF, and cover prepared-model slicing to CTB v5 and PM4U.

### Generation and model foundation

- Add the versioned JSON-lines generation protocol, process supervision, and deterministic mock sidecar with validated artifacts, progress, errors, cancellation, and crash handling.
- Add the native `lumislice-mdl` foundation for signed model catalogs, verified shared blobs, resumable downloads, model views, and compatible queue/state files.

### Models and supports

- Reduce automatic support density with connected overhang patches, explicit profile spacing, island coverage, and model-intersection culling.
- Apply Light, Medium, and Heavy profile changes to existing automatic supports immediately while preserving manual supports.
- Improve automatic orientation with support-count constraints and lower maximum cross-section selection for standing figures.

### Installation and verification

- Add reusable installed-GUI smoke checks and a physical Windows/ROG validation checklist.
- Parameterize the screenshot harness with `LUMISLICE_GUI` and `REPO_ROOT`.

### Text-to-model generation foundation

- Add the pinned stable-diffusion.cpp adapter for Z-Image-Turbo, Qwen3 and the ungated VAE, with exact local-model arguments, offline credential isolation, bounded diagnostics, PNG validation and process-tree cancellation.
- Add resumable text → image → segment → reconstruct → native-preparation orchestration. GPU stages run in separate, non-overlapping processes and persist hashed intermediates.
- Add the separate GUI text-flow controller and native mesh-preparation adapter for M3 modal/scene integration, plus mock process and GUI flow tests.

### File formats and inspection

- Import GLB 2.0 meshes with embedded buffers, indexed or unindexed triangles, interleaved accessors, and hierarchical node transforms. 3MF import now applies build-item and nested component transforms, including mirrored winding, and loads only objects referenced by the build.
- Open CTB v4, encrypted CTB v5, CBDDLP, Anycubic ZIP and binary containers (including PWS), Photon/Photon S/PHZ, CXDLP v3/v4, CWS, GOO/PRZ, FDG, LGS/LGS30/LGS4K, printer ZIP/CRMASLICE, SLC, SVGX, WOW/FHD, and QDX printer files in the desktop layer viewer or inspect them headlessly with `--inspect <file>`.
- CBDDLP exports now contain real 116×116 and 290×290 RGB565 previews generated from the sliced layers.
- Centralized native output-format selection, machine-aware writing, and inspection now cover **196 of 198 defaults** (106 previous plus **90 new**). Exactly **2 defaults** remain explicitly blocked before model loading and slicing, both `cxline`; no substitute format is selected.
- Add SLC 2.0 contour writing/reading for the two declared Phrozen Shuffle alternates and CRMASLICE G-code/PNG ZIP writing/reading for 12 Carima profiles. Physical acceptance on Phrozen and Carima printers remains unverified.

### Release hardening

- Package executable-relative Vulkan `lumislice-gen` and pinned stable-diffusion.cpp `sd-cli` sidecars, binary hash manifests, MDL model catalogs, and third-party notices in the Windows installer/portable and Linux portable/AppImage/deb layouts.
- Add optional MDL CUDA pack metadata and a Lux3D CUDA descriptor generator without adding CUDA to ordinary GUI packages.
- Add installed-sidecar reporting, clean-install discovery without `PATH`, project-association checks, and upgrade/uninstall smoke coverage that preserves external models and projects.
- Add local static packaging tests plus a comprehensive executable ROG validator and M7 checklist for real CUDA/Vulkan photo/text chains, VRAM release, cancellation, preparation, CTB v5/PM4U UVtools checks, and the physical installer matrix. Physical GPU/installer validation remains pending.

### Photo generation backend

- Remove the MPL-2.0 `option-ext` transitive dependency from all Lux3D builds by vendoring MIT/Apache-2.0 `dirs-sys` 0.5.0, replacing its sole helper call with standard `Option` equality and retaining upstream licence notices.
- Add optional pinned Lux3D CPU, Vulkan, and CUDA sidecar builds while keeping the ordinary mock/default build CUDA-free.
- Load raw MIT BiRefNet safetensors for segmentation, threshold difficult masks, enforce TripoSG's two extreme alpha bins, and skip segmentation when input alpha is already valid.
- Reconstruct from verified local standalone TripoSG GGUF weights with explicit run options, offline operation, backend/device reporting, named indeterminate progress, and cancellation checkpoints.
- Validate and hash `.partial` PNG/STL outputs by reloading them before atomic publication; report missing and corrupt weights through structured protocol errors.
- Add shared mock/real protocol fixture tests and an ignored real-weight CPU smoke test. GPU inference remains subject to physical ROG validation.

### Mock model generation

- Add **Create model** beside model import, with Russian and English photo/text flows, validated image previews, printer-aware height, print preparation, and collapsed quality, seed, wall and drain settings.
- Run deterministic mock image, background removal, reconstruction and preparation stages with cancellation, structured localized errors, retry, persistent cache-keyed artifacts and stale-job recovery. Completed jobs add one undoable model without replacing existing scene models.
- Add **Manage models** for required-route readiness, resumable mock downloads with bytes, speed and ETA, SHA-256 verification, repair, cancellation, retry, and optional CUDA/runtime packs.
- Extend the screenshot harness with reliable UTF-8 entry and deterministic generation scenarios; capture 1280×800 Russian and English forms, downloads, every stage, cancellation, crash/error retry, model management and scene insertion.
- Use one consistent Russian label for hollowing.

### Supports, hollowing and infill

- Add deterministic branching and tree supports with model avoidance and optional crosslinks. The existing manual support editor now rebuilds these structures from its editable contacts, and support structure choices are saved in projects and exposed by the CLI.
- Add manual drain holes with numeric position, arbitrary direction and length controls. Sealed cavities are highlighted as suction risks, and drain operations still reject results that leave a cavity sealed.
- Generate real three-axis lattice infill during hollowing. Density changes sliced layer pixels and resin use; automatic drains keep their channels open through the lattice. The standalone CLI now consumes `--infill-density` and accepts `--support-structure` and `--crosslinks`.
- Tolerance-weld numerically duplicated kernel-export vertices so drained 30% infill passes manifold reimport and support generation; regression coverage checks volume preservation, open drainage, nonempty supports, slicing, and encrypted CTB export.
- Add Russian and English controls for the new workflows.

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
- [Website](https://mitroshenkov87.github.io/meais-lumislice/) with download, install guide and screenshots, in English and Russian.
- Bonus sample: the scorpion-girl 1:20 STL, bundled in the packages and attached to the release.

### Known issues

- Auto supports are too dense on detailed figures (about 700 on the bonus model) and can hide the model in the 3D view.
- Choosing the Light support profile in the GUI does not apply; supports stay Medium.
- Auto-orientation may leave a standing figure upright when a 30–45° tilt would print better; rotate manually if needed.
- The Windows installer is built and tested in CI but not yet confirmed on a physical Windows PC.
