# Format writer limitations

Final integrated result: **90 additional native defaults are implemented**, on top of the previous 106, so **196 of 198 built-in profiles write and read their native format**. **Exactly 2 defaults remain explicitly blocked, both `cxline`.** CRMASLICE is implemented through the shared G-code/PNG ZIP writer, and QDX is implemented as `lumislice_fileformats::qdx`; both are registered in central parsing, writing, inspection, workflow export, and GUI/recent-file filters.

The counts are enforced by the [all-profile writer/reader and exact-block test](../crates/lumislice-fileformats/src/output.rs) against the 198 [default-format declarations](../crates/lumislice-core/data/output-formats.toml). The [central registry](../crates/lumislice-fileformats/src/output.rs) also includes the declared, implemented `pws`, `qdt`, and `slc` alternates. Alternates do not change the native-default count.

Verification for wave 8: all 175 `lumislice-fileformats` tests passed, including native write/read validation for every one of the 196 implemented defaults and the exact two-CXLINE block assertion. This is local round-trip evidence, not printer-acceptance evidence.

Custom printer profiles can select a generic implemented writer instead of being fixed to CBDDLP. Machine-bound CWS, GOO, PRZ, ZIP, and CRMASLICE variants still require their built-in machine profiles. QDX/QDT require 4000×8000 pixels, WOW requires 480×854, and FHD requires 1920×1080; incompatible custom geometry is rejected before slicing. The selected writer is stored in the custom profile and the project's printer record.

## Search coverage

The search covered the Carima Slicer V2, PioCreat/PioNext software center, EMAKE3D support pages, and Phrozen Shuffle documentation; the [CHITUBOX printer/format matrix](https://docs.chitubox.com/en-US/chitubox/latest/introduction); GitHub repository, code, issue, and pull-request searches for `crmaslice`, `cxline`, `CXLINEV2`, `qdx`, `qdt`, `slc`, `QDXgenerator`, `JieHe`, vendor names, and printer names; and the complete UVtools tree at commit [`90b4382`](https://github.com/sn4k3/UVtools/tree/90b4382ccdc7ab48fe835f8945fc7175ad390db0). English and Chinese queries covered SDKs, format documentation, encoders, manuals, and sample specifications.

QDX has a public PNG-to-QDX [encoder](https://github.com/umbacos/QDXgenerator/blob/1ccb617570f097e0678a9777e0241031ceb80eac/qdxfromPNG.py) and [analyzer/layout description](https://github.com/umbacos/QDXgenerator/blob/1ccb617570f097e0678a9777e0241031ceb80eac/qdxanalyzer.py) specifically for Galaxy 1. The implementation uses its `030` header, thumbnail and print-run sections, alternating-layer mirroring, and `layers|triplets + 2 * layers` trailer. UVtools supports only QDT among these suffixes; its tree contains no QDX, CRMASLICE, CXLINE, or Phrozen SLC handler.

## `.qdt` — implemented Galaxy 1 alternate

The public [UVtools QDT implementation](https://github.com/sn4k3/UVtools/blob/90b4382ccdc7ab48fe835f8945fc7175ad390db0/UVtools.Core/FileFormats/QDTFile.cs) specifies the `019` header, 8000×4000 raster, 800×400 thumbnails, vertical white runs, relative same-column moves, absolute column changes, alternating-layer mirroring, and a trailer containing only the layer count. [`qdt.rs`](../crates/lumislice-fileformats/src/qdt.rs) implements those rules independently, rotates to and from the Galaxy profile's 4000×8000 orientation, thresholds grayscale at 128, and validates coordinates, run lengths, layer numbering, and trailer count. Tests include a golden relative-run vector and a two-layer full-resolution writer/reader round trip that checks binary pixels and orientation.

## `.crmaslice` — implemented, 12 printers

Exact printer IDs:

- `carima-dm400`
- `carima-imc-110`, `carima-imc-57`, `carima-imc-76`, `carima-imc-96`
- `carima-imd-110`, `carima-imd-124`, `carima-imd-57`, `carima-imd-76`, `carima-imd-96`
- `carima-iml`, `carima-x1`

The implementation uses the existing G-code/PNG ZIP writer with the `.crmaslice` extension: `preview.png`, `preview_cropping.png`, one-based layer PNGs, and `run.gcode`. All 12 profiles have writer/reader round-trip coverage, including archive entries, raster layers, and print settings.

This representation rests on Encrust's [CRMASLICE decision](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/decisions/0374-write-prz-as-goo-and-crmaslice-as-zip.md) and [G-code/PNG ZIP description](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/formats/gcode-zip.md). Encrust is AGPL-licensed; its published description was used only as format documentation, and no implementation code was copied. Compatibility with a real Carima machine is **unverified**.

A vendor-produced `.crmaslice` export and a physical print are still needed to confirm archive entries, preview dimensions, header keys, machine G-code, and printer acceptance.

## `.cxline` — blocked, 2 printers

Exact printer IDs: `pionext-d158`, `pionext-d160`.

The owner dropped CXLINE implementation on 2026-12-16. The [PioCreat software center](https://www.piocreat3d.com/software) distributes proprietary slicers, and the CHITUBOX matrix confirms the suffix association. No vendor SDK, complete format specification, or known-good D158/D160 sample export is present in the repository.

The most detailed lead is the [CXLINE v2 static map](https://github.com/Mar2ianen/open-halot-one/blob/cc07e05d3cd7b412ef1eceee24f689716d2417f1/docs/cxline-v2-format.md), reconstructed from a vendor DLL. It explicitly lacks sample validation and leaves header byte order, string placement, point types, coordinate units/origin, rasterization, and calibration behavior unresolved. Encrust publishes a different [CXLINE layout and writer claim](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/formats/cxline.md), states that no output has been printed, and conflicts with the static map on primitive byte order and terminal marker (`CXSW3D` versus `CXLINEV2`). These sources are insufficient to choose a writable contract.

CXDLP raster files cannot be relabeled as CXLINE: the located CXLINE descriptions contain polygon/path records with different parameters, area data, checksums, and rendering rules.

Unblock with the vendor CXLINE SDK/specification, or known-good D158 and D160 exports with complete slicer settings, asymmetric expected layers, and printer-accepted path/raster comparisons. Those artifacts must resolve the conflicts above and verify checksum, preview, and path semantics.

## `.slc` — implemented alternate for 2 printers

Exact printer IDs: `phrozen-shuffle`, `phrozen-shuffle-xl`.

[`slc.rs`](../crates/lumislice-fileformats/src/slc.rs) implements the public [3D Systems SLC 2.0 description](https://paulbourke.net/dataformats/slc/): an ASCII header ending in CR LF `0x1A`, a 256-byte reserved section, little-endian sampling entries, closed contour layers, and the `0xFFFFFFFF` terminator. The writer thresholds sliced layer masks at 128, traces pixel-edge boundaries, emits exterior contours counter-clockwise and interior contours clockwise, and supports variable layer-thickness sampling entries. The reader parses contours directly and can reconstruct binary layer rasters.

Tests compare source and decoded contours/layers, verify winding and holes, expand repeated contour intervals, exercise both Shuffle alternates, and reject malformed input. SLC does not carry the source job's exposure/motion settings or grayscale pixels. Printer acceptance on Phrozen Shuffle and Shuffle XL is **unverified**; known-good vendor exports and physical prints are still needed.

## Why QDT cannot substitute for `.qdx`

The CHITUBOX matrix lists `.qdx` and `.qdt` separately for `emake3d-galaxy-1`. [UVtools QDT](https://github.com/sn4k3/UVtools/blob/90b4382ccdc7ab48fe835f8945fc7175ad390db0/UVtools.Core/FileFormats/QDTFile.cs) writes header version `019` and a trailer containing only the layer count. QDX uses version `030` and the triplet-check trailer described above. Renaming QDT output to `.qdx` produces the wrong header and trailer and omits QDX's count check; the QDX module writes the QDX representation directly.
