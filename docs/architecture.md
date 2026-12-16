# Lumislice architecture

This document describes how Lumislice is organised, which parts exist today, and how the remaining parts are planned. It is a plan, not a record of finished work; sections marked *(planned)* are not implemented yet.

## Goals

- Pick a printer from the built-in list and print: no manual parameter entry.
- Write the files the printers read as-is through the native format registry, covering 184 built-in defaults and explicitly blocking the 14 defaults without an implemented writer.
- One engine shared by the command-line tool and the desktop application.
- Slicing on the CPU by default, with an optional GPU mode.

## Workspace layout

Existing crates:

| Crate | Role |
| --- | --- |
| `lumislice-core` | Shared data model: `PrintJob`, `Layer`, `LayerImage`, `LayerParams`, print settings. |
| `lumislice-slice` | STL loading, plane/mesh intersection (`slice_at_z`), rasterisation of contours into layer images. |
| `lumislice-fileformats` | Native readers/writers, machine-aware dispatch, archive and binary containers, layer codecs, previews, and sliced-file inspection. |
| `lumislice-mesh-ops` | Manifold mesh import/export, hollowing and drain holes through `manifold-rust`. |
| `lumislice-supports` | Overhang/island detection, profile-driven support geometry and boolean union. |
| `lumislice-cli` | Command-line front end. |
| `lumislice-gui` | Desktop application, localized controls, multi-model scene editing, GPU viewport, slicing and native-format export. Scene state and undoable commands live in `scene.rs`. |
| `lumislice-gen-protocol` | Versioned JSON-lines generation requests, events and artifact validation. |
| `lumislice-gen` | Mock generation sidecar, process supervision, stable-diffusion.cpp adapter and sequential text-to-model orchestration. |
| `lumislice-mdl` | Shared model manifests, verified content-addressed blobs and model views. |

Planned crates *(planned)*:

| Crate | Role |
| --- | --- |
| `lumislice-printers` | Built-in printer database (TOML data embedded at build time), lookup, validation, import from an existing print file. |
| `lumislice-formats-ext` | Further output formats as they are added. |

## Pipeline

Lumislice processes a job in a fixed order. Each stage reads the result of the previous one, so the same order is used by the command-line tool and the desktop application.

```
model file ─► import ─► repair ─► scale ─► orient
           ─► hollow ─► infill ─► drain holes ─► supports
           ─► layout ─► slice ─► anti-aliasing ─► previews
           ─► file writer ─► printer file
```

1. **Import.** STL today. OBJ and 3MF are planned through the `mesh` crate of craft-libs (STL, OBJ/MTL, glTF, 3MF, PLY readers behind one neutral mesh model).
2. **Repair.** Weld vertices, fix normals and orientation, close holes, detect non-manifold edges *(planned)*.
3. **Scale.** Apply model and unit scaling.
4. **Orient.** Manual rotation and an auto-orient helper *(planned)*.
5. **Hollow.** Offset an inner wall with Minkowski erosion and remove it with a boolean difference. Default wall thickness 2 mm.
6. **Infill.** Fill the hollow interior with a lattice at a chosen density *(planned)*. The CLI accepts `--infill-density` (default 30%) but the lattice stage is not implemented yet.
7. **Drain holes.** Find each enclosed internal surface and subtract a vertical cylinder at its lowest point, opening the cavity below the model. Default hole diameter 5 mm. After subtraction, surface connectivity and orientation validate that no enclosed cavity remains; an unresolved cavity stops the job with an error.
8. **Supports:** island and overhang detection, then contact-tip, pillar and raft geometry, with Light, Medium and Heavy presets built from our extracted defaults. The union uses `manifold-rust`.
9. **Layout.** Place, copy, and automatically arrange models on the plate, sized from the selected printer's build volume. The GUI applies one undoable layout command; the CLI slices one model.
10. **Slice.** Intersect the mesh with each layer plane at mid-height, build contours, rasterise to a grayscale layer image. Exists on the CPU.
11. **Anti-aliasing.** Grayscale edge coverage, level selectable (the `--anti-alias-level` option exists).
12. **Previews.** 200×125 and 400×300 preview images in the file (exists).
13. **File writer.** The central registry selects the printer's native writer and supplies its actual ID/name/profile to machine-specific formats. Native coverage is 184 defaults; 12 `crmaslice` and 2 `cxline` defaults remain explicitly blocked.

## Slicing: CPU reference and optional GPU mode

- **CPU is the default and the reference path.** It is deterministic and runs everywhere.
- **GPU slicing is an optional extra mode** *(planned)*, built on wgpu compute/raster passes: rasterise triangle cross-sections or coverage per layer into a texture, then read back the layer image.
- **Equivalence rule:** both paths must produce identical layers within an anti-aliasing tolerance. A test slices the same model through both paths and compares every layer pixel by pixel, allowing a small per-pixel grayscale difference only on edge pixels. The CPU result is the oracle.
- Selection: `--slicer cpu|gpu` on the CLI and a setting in the GUI; if no suitable GPU is available the GPU mode falls back to the CPU.

## Printer database

- Open data files in the repository (TOML, one per vendor), embedded in the binary so the tools work offline.
- Entry fields: id, vendor, model, resolution X/Y, display size X/Y in mm, build height, output format and version, encryption required, mirror, default exposure/lift values where known, and the source of the entry.
- `--printer "<model>"` fills all machine parameters; `--list-printers` lists the database; explicit flags override.
- Import of machine parameters from any implemented sliced-file reader.

## Format-writer registry

Each printer database entry lists the output formats that model accepts. Lumislice keeps a registry that maps a format name to the writer that produces it, so the writer is chosen from the printer, not from a file extension guessed at write time.

- The selected printer entry carries its allowed output formats and a default format.
- The registry resolves that format name, plus any declared implemented alternates, to one writer (for example `ctb` to CTB v4 or encrypted v5 according to the profile, `cbddlp` to CBDDLP, `pm4u` to Anycubic ZIP, and `pws` to the binary Anycubic writer).
- Machine-aware formats receive the selected printer's full name or stable ID, so GOO/PRZ/CXDLPv4 profile selection and CWS/printer-ZIP layout selection do not depend on a generic job label.
- Adding a format means registering a new writer under its name; callers do not change.
- When a printer accepts several formats, the default is used unless the caller asks for another allowed one.

## Desktop application and 3D viewport

The first desktop application uses `eframe` and `egui` for controls and `wgpu` for rendering. The viewport is an `egui_wgpu` paint callback with a WGSL lighting shader, an orbit camera, and a build-plate grid sized from the selected printer.

- Printer selection and vendor filtering use `PrinterDatabase::built_in` directly. Resin profiles load from `ResinDatabase`; editable print settings live in the in-memory project profile and feed slicing and export.
- STL, OBJ, and 3MF import produces the same `Mesh` used by the CLI. 3MF units are converted to millimetres.
- Hollowing, drainage, support generation, slicing, and native-format export call the existing engine crates. Long operations run on worker threads.
- Russian and English interface strings and short tooltips are built in. The default Dark Charcoal theme uses a `#0E0E10` background, `#141416` panels, light `#D6D6D9` text, and a restrained `#D9A441` amber accent.
- The startup screen and About window use the current branding assets and application version.
- Multiple models can be selected in the list or by viewport picking. Numeric transforms, duplication, deletion, plate dropping, automatic layout, and undo/redo operate on the shared scene; slicing accepts the active model or all models.
- Interactive 3D transform gizmos and layer preview are planned.

## Text-to-model generation

`lumislice-gen::sd` launches the pinned stable-diffusion.cpp `sd-cli` directly with an argument array. The prompt is wrapped internally, Z-Image-Turbo runs at CFG 1.0 for 8 steps at 1024 × 1024, and all three model paths must name local regular files. Hub credentials are removed, offline mode is set, diagnostics are bounded, and cancellation kills the whole process tree. A `.partial.png` staging file is renamed to `.partial`, decoded, dimension-checked and hashed before atomic publication.

`lumislice-gen::text_pipeline` runs text-to-image, BiRefNet segmentation, TripoSG reconstruction and native preparation in that order. Every generation stage uses a new process and waits for process exit before the next starts. `source.png`, `matte.png`, `model.stl`, `prepared.stl` and `resume.json` live in the job directory. Resume keys cover the wrapped input, seed, immutable model/runtime revisions, reconstruction parameters and native-preparation options; plaintext prompts are not written to the resume file.

The GUI integration boundary is `lumislice-gui/src/text_generation.rs`. Its controller exposes stage, cancellation, failure, retry and completion states for the M3 modal, and `MeshNativePrep` validates, scales and optionally hollows/drains the reconstructed mesh. Scene insertion remains an M3 responsibility.

## Command-line tool

`lumislice` slices a model and writes the printer file. It stays a thin front end over the same engine the GUI uses, so both produce the same output.

## Testing

- Unit tests per crate; round-trip tests for every file format.
- End-to-end tests: slice the sample cube, write each format, read it back.
- External check with the UVtools command-line tool on produced files.
- CPU/GPU layer equivalence test once the GPU mode exists.
- Printer database integrity test: unique ids, positive dimensions, a source on every entry.

## Roadmap

1. Printer database, `--printer`, `--list-printers`, import from file.
2. Architecture notes and data inventory.
3. Hollowing, drain holes and profile-driven supports (complete); infill lattice remains planned.
4. First GUI with RU/EN and tooltips (complete); scene editing and layer preview are planned.
5. Optional GPU slicing.
