# Lumislice architecture

This document describes how Lumislice is organised and which parts exist today. Features that remain unimplemented are marked *(planned)*.

## Goals

- Pick a printer from the built-in list and print: no manual parameter entry.
- Write the files the printers read as-is through the native format registry, covering 196 built-in defaults and explicitly blocking the 2 defaults without an implemented writer.
- One engine shared by the command-line tool and the desktop application.
- Slicing on the CPU, with an optional wgpu compute backend and automatic CPU fallback in `auto` mode.

## Workspace layout

Existing crates:

| Crate | Role |
| --- | --- |
| `lumislice-core` | Shared data model, printer/resin databases, output capabilities, `PrintJob`, `Layer`, `LayerImage`, and `LayerParams`. |
| `lumislice-slice` | Mesh representation, STL loading, plane/mesh intersection (`slice_at_z`), and rasterisation of contours into layer images. |
| `lumislice-fileformats` | Native readers/writers, machine-aware dispatch, archive and binary containers, layer codecs, previews, and sliced-file inspection. |
| `lumislice-mesh-ops` | Mesh analysis and repair, automatic orientation primitives, hollowing, lattice infill, drain holes, Booleans, cuts, splits, thickness checks, and advanced repair through `manifold-rust`. |
| `lumislice-supports` | Overhang/island detection, profile-driven support geometry and boolean union. |
| `lumislice-workflow` | Shared model I/O, scene and multi-platform state, preparation, slicing, projects, layer editing support, calibration, export, and network printing. |
| `lumislice-cli` | Command-line front end. |
| `lumislice-gui` | Desktop application, localized controls, multi-model scene editing, GPU viewport, slicing and native-format export. Scene state and undoable commands live in `lumislice-workflow/src/scene.rs`. |
| `lumislice-control` | Versioned automation DTOs and the stateful headless MCP server. |
| `lumislice-gen-protocol` | Versioned JSON-lines generation requests, events and artifact validation. |
| `lumislice-gen` | Mock generation sidecar, process supervision, stable-diffusion.cpp adapter and sequential text-to-model orchestration. |
| `lumislice-mdl` | Shared model manifests, verified content-addressed blobs and model views. |

## Pipeline

Lumislice processes a job in a fixed order. The shared workflow engine supplies the same model preparation, slicing, settings, and writer dispatch to the command-line tool and desktop application.

```
model file ─► import ─► repair ─► scale ─► orient
           ─► hollow ─► infill ─► drain holes ─► supports
           ─► layout ─► slice ─► image processing ─► previews
           ─► file writer ─► printer file
```

1. **Import.** STL, OBJ, 3MF, and GLB are implemented in `lumislice-workflow/src/mesh_io.rs` and `mesh_io/glb.rs`. OBJ meshes are triangulated, 3MF units are converted to millimetres, and imported coordinates are validated.
2. **Repair.** `lumislice-mesh-ops` provides tolerant vertex welding, degenerate/duplicate cleanup, bounded-hole filling, winding repair, manifold validation, self-intersection reporting, shell selection, coating, and sharp-triangle operations.
3. **Scale.** Model and unit scaling are applied through scene transforms or preparation settings.
4. **Orient.** Manual numeric/gizmo rotation, lay-flat placement, base-face selection, and automatic orientation are implemented. `lumislice-workflow/src/orient.rs` supports balanced, support-area, minimum-height, minimum-cross-section, protected-face, and weighted objectives.
5. **Hollow.** Offset an inner wall with Minkowski erosion and remove it with a boolean difference. Default wall thickness is 2 mm. The GUI stores a non-destructive recipe and re-evaluates it from the source mesh.
6. **Infill.** `lumislice-mesh-ops/src/infill.rs` builds three-axis, BCC, or FCC open lattices with configurable density and cell size, clips them to the model, keeps drains clear, and unions the result with the shell.
7. **Drain holes.** Automatic drains open each enclosed internal surface at its lowest point; directed manual drains accept an arbitrary position, direction, diameter, and length. After subtraction, surface connectivity and orientation validate that no enclosed cavity remains; an unresolved cavity stops the job with an error. Default hole diameter is 5 mm.
8. **Supports.** Island and overhang detection feed contact-tip, pillar, branch/tree, crosslink, and raft geometry. Light, Medium and Heavy presets, painting, and global/per-contact parameters use `lumislice-supports` and undoable scene state. Rayon processes ordered layer chunks, contact patches, collision groups, and crosslink candidates; output ordering is fixed across thread counts. Layer analysis crops to the mesh bounds with a two-pixel margin, collision routing uses a triangle BVH, and XY hash grids replace exhaustive spacing and crosslink searches. Support generation runs off the GUI thread with layer progress and per-layer cancellation. Contact placement consolidates repeated layer-island sightings within level spacing and a 1 mm Z coverage window, then fills overhangs sparsely using angle-scaled area sampling, same-height bridging rejection, and greedy tiny-area coverage; connected-mesh islands remain mandatory. `estimate_supports` and `estimate_supports_for_faces` provide a fast coarse contact/volume estimate for orientation and previews without rasterizing layers or constructing solids.
9. **Layout.** Place, copy, and automatically arrange models with convex-hull nesting, rotation, spacing, and support-contact bounds. Multiple named platforms retain independent scenes, printers, settings, and jobs in `lumislice-workflow/src/platform.rs`.
10. **Slice.** `lumislice-workflow/src/engine.rs` intersects each world mesh with layer planes, builds contours, and rasterises grayscale layer images on parallel CPU workers. Variable-height schedules, per-layer edits, per-model parameter jobs, and cross-section-area adaptive layers are supported.
11. **Image processing.** Anti-aliasing, blur, XY compensation, morphology, light PWM, grayscale calibration, display correction, and optional printer masks are applied according to `PrintSettings` and writer capabilities.
12. **Previews.** Writers generate the preview representation required by each format; CTB and related formats include 200×125 and 400×300 previews.
13. **File writer.** The central registry in `lumislice-fileformats/src/output.rs` selects the printer's native writer and supplies its actual ID/name/profile to machine-specific formats. Native coverage is 196 defaults; 2 `cxline` defaults remain explicitly blocked. Implemented `pws`, `qdt`, and `slc` alternates are selectable.

## Slicing: CPU reference and optional GPU mode

- **CPU is the deterministic reference path.** Triangle/plane intersection, Z-chunking, layer scheduling, anti-aliasing accumulation, morphology, blur, grayscale calibration and printer masks remain shared CPU code.
- **The optional GPU path is implemented in `lumislice-slice/src/gpu.rs`.** A wgpu compute pass marks even-odd scanline crossings in an atomic parity buffer; a second pass resolves each row into an 8-bit layer bitmap. The GUI viewport renderer is separate from this headless device and does not require a window or surface.
- **Anti-aliasing uses the same sample origins as CPU.** Each GPU sample is read back and accumulated by the shared code, so grayscale averaging and all later layer processing follow the CPU path. Buffer limits, malformed inputs and readback failures are reported as backend errors.
- **Selection and fallback:** `PrintSettings::slicer_backend` stores `auto` (default), `cpu`, or `gpu`. `auto` probes for an adapter, uses GPU when available, and retries the complete job on CPU after a probe or GPU execution failure. Explicit `gpu` returns an availability/execution error instead of silently changing the requested backend. Slice results record the actual backend, adapter and fallback reason.
- **Interfaces:** the standalone and headless CLI accept `--slicer auto|cpu|gpu`; `job.slice` accepts the same per-run control/MCP override; full settings operations persist the field. The GUI selector is under **Prepare → Advanced → Slicer Backend**, with a command-palette action to cycle the setting. GUI and CLI completion status identify the backend that ran.
- **Equivalence tests:** binary layers must match CPU exactly. Anti-aliased layers allow a maximum per-pixel difference of one gray level. Tests compare direct rasterization and complete engine jobs, run on software adapters such as llvmpipe/lavapipe, and print an explicit skip message when no adapter exists.
- **Benchmark:** `lumislice bench-slice <model> [printer/geometry options]` loads and prepares one scene, then times full CPU and forced-GPU slicing, reports the adapter, speed ratio and pixel differences. GPU device/shader setup, transfers and readback are included. Small models and software adapters can be slower on GPU; the command is a measurement tool, not a claim of universal acceleration.
- GPU island/overhang issue analysis is not implemented; existing layer issue analysis remains CPU-based.

## Printer database

- Open TOML data files in `lumislice-core`, one per vendor, are embedded in the binary so the tools work offline.
- Entry fields include id, vendor, model, resolution X/Y, display size X/Y in mm, build height, output format and version, encryption requirement, mirroring, default exposure/lift values where known, and the source of the entry.
- `--printer "<model>"` fills machine parameters; `--list-printers` lists the database; explicit flags override defaults.
- `lumislice-fileformats/src/profile.rs` imports machine parameters from supported sliced-file profiles.

## Format-writer registry

Each printer database entry lists the output formats that model accepts. Lumislice keeps a registry that maps a format name to the writer that produces it, so the writer is chosen from the printer, not from a file extension guessed at write time.

- The selected printer entry carries its allowed output formats and a default format.
- The registry resolves that format name, plus any declared implemented alternates, to one writer (for example `ctb` to CTB v4 or encrypted v5 according to the profile, `cbddlp` to CBDDLP, `pm4u` to Anycubic ZIP, `pws` to the binary Anycubic writer, and `qdt` to the Galaxy 1 alternate writer).
- Machine-aware formats receive the selected printer's full name or stable ID, so GOO/PRZ/CXDLPv4 profile selection and CWS/printer-ZIP layout selection do not depend on a generic job label.
- Adding a format means registering a new writer under its name; callers do not change.
- When a printer accepts several formats, the default is used unless the caller asks for another allowed one. Unsupported formats fail validation before slicing or export.

## Desktop application and 3D viewport

The desktop application uses `eframe` and `egui` for controls and `wgpu` for rendering. The viewport is an `egui_wgpu` paint callback with a WGSL lighting shader, an orbit camera, and a build-plate grid sized from the selected printer.

- Printer selection and vendor filtering use `PrinterDatabase::built_in` directly. Resin profiles load from `ResinDatabase`; editable print settings live in the in-memory project profile and feed slicing and export.
- STL, OBJ, 3MF, and GLB import produces the same `Mesh` used by the CLI. Sliced printer files open through `lumislice-fileformats/src/inspect.rs` for layer inspection and editing.
- Hollowing, drainage, support generation, mesh operations, slicing, and native-format export call the shared engine crates. Long operations run on worker threads.
- Russian and English interface strings and short tooltips are built in. The default Dark Charcoal theme uses a `#0E0E10` background, `#141416` panels, light `#D6D6D9` text, and a restrained `#D9A441` amber accent.
- The startup screen and About window use the current branding assets and application version.
- Multiple models can be selected in the list or by viewport picking. Interactive transform gizmos, numeric transforms, duplication, deletion, plate dropping, automatic layout, and undo/redo operate on the shared scene; slicing accepts the active model or all models.
- Layer preview includes decoded images, Z/3D context, issue navigation, inspection and comparison, undoable pixel tools, bounded-range stroke replay, and PNG import/export in `lumislice-gui/src/layer_preview.rs` and `layer_tools.rs`.
- Collision/measurement tools, continuous wall-thickness viewport colors, multiple platforms, labels, geometry operations, advanced repair, and separate-model export are implemented in their respective GUI and workflow modules.

## Text-to-model generation

`lumislice-gen::sd` launches the pinned stable-diffusion.cpp `sd-cli` directly with an argument array. The prompt is wrapped internally, Z-Image-Turbo runs at CFG 1.0 for 8 steps at 1024 × 1024, and all three model paths must name local regular files. Hub credentials are removed, offline mode is set, diagnostics are bounded, and cancellation kills the whole process tree. A `.partial.png` staging file is renamed to `.partial`, decoded, dimension-checked and hashed before atomic publication.

`lumislice-gen::text_pipeline` runs text-to-image, BiRefNet segmentation, TripoSG reconstruction and native preparation in that order. Every generation stage uses a new process and waits for process exit before the next starts. `source.png`, `matte.png`, `model.stl`, `prepared.stl` and `resume.json` live in the job directory. Resume keys cover the wrapped input, seed, immutable model/runtime revisions, reconstruction parameters and native-preparation options; plaintext prompts are not written to the resume file.

The GUI integration is split between `lumislice-gui/src/text_generation.rs`, `generation.rs`, and `app.rs`. Controllers expose stage, cancellation, failure, retry and completion states; `MeshNativePrep` validates, scales and optionally hollows/drains the reconstructed mesh. Completed meshes can be inserted into the scene as one undoable action.

## Command-line tool

`lumislice-cli` slices a model and writes the printer file. It stays a thin front end over the same engine the GUI uses, so both produce the same output.

## Testing

- Unit tests per crate; round-trip tests for implemented file formats.
- End-to-end tests: slice the sample cube, write each format, read it back.
- External check with the UVtools command-line tool on produced files.
- CPU/GPU layer equivalence tests: exact binary pixels and a one-gray-level AA tolerance, with explicit no-adapter skips.
- Printer database integrity test: unique ids, positive dimensions, a source on every entry.

## Roadmap

1. GPU island/overhang issue analysis on the optional wgpu backend, with CPU-equivalence coverage and profiling.
2. CXLINE writers only after authoritative specifications or validated vendor artifacts resolve their formats. Physical Carima CRMASLICE and Phrozen SLC acceptance also remains to be validated.
3. Other deferred proposals and their demand/implementation constraints are tracked in `feature-research.md`.
