# Format writer limitations

Final integrated result: **78 additional native defaults are implemented**, on top of the previous 106, so **184 of 198 built-in profiles write and read their native format**. **Exactly 14 defaults remain explicitly blocked: 12 `crmaslice` and 2 `cxline`.** QDX is implemented as `lumislice_fileformats::qdx` and registered in central parsing, writing, inspection, workflow export, and GUI/recent-file filters.

The counts are enforced by the [all-profile writer/reader and exact-block test](../crates/lumislice-fileformats/src/output.rs) against the 198 [default-format declarations](../crates/lumislice-core/data/output-formats.toml). The [central registry](../crates/lumislice-fileformats/src/output.rs) also includes the declared, implemented `pws` and `qdt` alternates. The declared `slc` alternate remains unavailable for the reason below; neither alternate changes the native-default count.

## Search coverage

The search covered the Carima Slicer V2, PioCreat/PioNext software center, EMAKE3D support pages, and Phrozen Shuffle documentation; the [CHITUBOX printer/format matrix](https://docs.chitubox.com/en-US/chitubox/latest/introduction); GitHub repository, code, issue, and pull-request searches for `crmaslice`, `cxline`, `CXLINEV2`, `qdx`, `qdt`, `slc`, `QDXgenerator`, `JieHe`, vendor names, and printer names; and the complete UVtools tree at commit [`90b4382`](https://github.com/sn4k3/UVtools/tree/90b4382ccdc7ab48fe835f8945fc7175ad390db0). English and Chinese queries covered SDKs, format documentation, encoders, manuals, and sample specifications.

QDX has a public PNG-to-QDX [encoder](https://github.com/umbacos/QDXgenerator/blob/1ccb617570f097e0678a9777e0241031ceb80eac/qdxfromPNG.py) and [analyzer/layout description](https://github.com/umbacos/QDXgenerator/blob/1ccb617570f097e0678a9777e0241031ceb80eac/qdxanalyzer.py) specifically for Galaxy 1. The implementation uses its `030` header, thumbnail and print-run sections, alternating-layer mirroring, and `layers|triplets + 2 * layers` trailer. UVtools supports only QDT among these suffixes; its tree contains no QDX, CRMASLICE, CXLINE, or Phrozen SLC handler.

## `.qdt` — implemented Galaxy 1 alternate

The public [UVtools QDT implementation](https://github.com/sn4k3/UVtools/blob/90b4382ccdc7ab48fe835f8945fc7175ad390db0/UVtools.Core/FileFormats/QDTFile.cs) specifies the `019` header, 8000×4000 raster, 800×400 thumbnails, vertical white runs, relative same-column moves, absolute column changes, alternating-layer mirroring, and a trailer containing only the layer count. [`qdt.rs`](../crates/lumislice-fileformats/src/qdt.rs) implements those rules independently, rotates to and from the Galaxy profile's 4000×8000 orientation, thresholds grayscale at 128, and validates coordinates, run lengths, layer numbering, and trailer count. Tests include a golden relative-run vector and a two-layer full-resolution writer/reader round trip that checks binary pixels and orientation.

## `.crmaslice` — blocked, 12 printers

Exact printer IDs:

- `carima-dm400`
- `carima-imc-110`, `carima-imc-57`, `carima-imc-76`, `carima-imc-96`
- `carima-imd-110`, `carima-imd-124`, `carima-imd-57`, `carima-imd-76`, `carima-imd-96`
- `carima-iml`, `carima-x1`

The [Carima Slicer V2 page](https://carima.com/Carima_Slicer_V2) provides proprietary slicing software, while the CHITUBOX matrix establishes only the printer-to-suffix association. No public Carima SDK, container schema, G-code dialect specification, or writer API was found.

Encrust's [CRMASLICE decision](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/decisions/0374-write-prz-as-goo-and-crmaslice-as-zip.md) asserts that these printers consume its [G-code/PNG ZIP](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/formats/gcode-zip.md). Its provenance names no authoritative specification or reproducible Carima artifact, and the decision provides no printer validation. Renaming an existing ZIP writer would therefore assume the archive entries, preview sizes, header keys, and machine G-code that still need confirmation.

Unblock with a Carima format/SDK specification, or a vendor-produced `.crmaslice` export accompanied by its source project, complete settings, expected layer images, and confirmation that the target machine accepts it.

## `.cxline` — blocked, 2 printers

Exact printer IDs: `pionext-d158`, `pionext-d160`.

The [PioCreat software center](https://www.piocreat3d.com/software) distributes proprietary slicers, and the CHITUBOX matrix confirms the suffix association. No vendor SDK or complete format specification was found.

The most detailed lead is the [CXLINE v2 static map](https://github.com/Mar2ianen/open-halot-one/blob/cc07e05d3cd7b412ef1eceee24f689716d2417f1/docs/cxline-v2-format.md), reconstructed from a vendor DLL. It explicitly lacks sample validation and leaves header byte order, string placement, point types, coordinate units/origin, rasterization, and calibration behavior unresolved. Encrust publishes a different [CXLINE layout and writer claim](https://github.com/vvvlladimir/Encrust/blob/d37a3e59408a6bf86cd1e9258fe176350e651c7a/docs/formats/cxline.md), states that no output has been printed, and conflicts with the static map on primitive byte order and terminal marker (`CXSW3D` versus `CXLINEV2`). These sources are insufficient to choose a writable contract.

CXDLP raster files cannot be relabeled as CXLINE: the located CXLINE descriptions contain polygon/path records with different parameters, area data, checksums, and rendering rules.

Unblock with the vendor CXLINE SDK/specification, or known-good D158 and D160 exports with complete slicer settings, asymmetric expected layers, and printer-accepted path/raster comparisons. Those artifacts must resolve the conflicts above and verify checksum, preview, and path semantics.

## `.slc` — unavailable alternate for 2 printers

Exact printer IDs: `phrozen-shuffle`, `phrozen-shuffle-xl`.

The CHITUBOX matrix establishes the `.slc` suffix association but does not specify the representation. No Phrozen SDK, container schema, encoder, or authoritative sample specification was found, and the pinned UVtools tree has no SLC handler. Generic 3D Systems stereolithography-contour material describes a different use of the suffix; it does not establish Phrozen's layer representation, exposure/motion metadata, previews, orientation, or printer acceptance. Relabeling the existing ZIP or CBDDLP writers would therefore invent a format.

Unblock with Phrozen's SLC specification or known-good exports for both printer variants, including source projects, complete settings, expected layers, and evidence that the target machines accept the files. Those artifacts must define a reader/writer contract and round-trip expectations before `.slc` is enabled.

## Why QDT cannot substitute for `.qdx`

The CHITUBOX matrix lists `.qdx` and `.qdt` separately for `emake3d-galaxy-1`. [UVtools QDT](https://github.com/sn4k3/UVtools/blob/90b4382ccdc7ab48fe835f8945fc7175ad390db0/UVtools.Core/FileFormats/QDTFile.cs) writes header version `019` and a trailer containing only the layer count. QDX uses version `030` and the triplet-check trailer described above. Renaming QDT output to `.qdx` produces the wrong header and trailer and omits QDX's count check; the QDX module writes the QDX representation directly.
