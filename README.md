# MEAIS Lumislice

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/lumislice-lockup-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/branding/lumislice-lockup-light.png">
    <img src="assets/branding/lumislice-lockup-light.png" alt="MEAIS Lumislice" width="480">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/delip/declauded"><img src="https://raw.githubusercontent.com/delip/declauded/main/declauded.svg" alt="declauded" height="20"></a>
</p>

<p align="center">
  <b>English</b> · <a href="README.ru.md">Russian README</a><br>
  <a href="https://mitroshenkov87.github.io/meais-lumislice/">Website</a> ·
  <a href="https://github.com/Mitroshenkov87/meais-lumislice/releases/tag/v10.12.0">Download 10.12.0</a> ·
  <a href="docs/install-and-usage.md">Install guide</a> ·
  <a href="https://mitroshenkov87.github.io/meais-lumislice/MEAIS-Lumislice-v10.12.0-User-Guide.pdf">User Guide (PDF, EN)</a> ·
  <a href="https://mitroshenkov87.github.io/meais-lumislice/MEAIS-Lumislice-v10.12.0-User-Guide-RU.pdf">User Guide (PDF, RU)</a>
</p>

<p align="center">
  <a href="https://github.com/Mitroshenkov87/meais-lumislice/releases/tag/v10.12.0"><img alt="Download" src="https://img.shields.io/badge/download-v10.12.0-d9a441"></a>
  <a href="https://github.com/Mitroshenkov87/meais-lumislice/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Mitroshenkov87/meais-lumislice/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="License" src="https://img.shields.io/badge/license-Apache%202.0--NC-blue">
</p>

**MEAIS Lumislice is a free, open-source slicer for resin (MSLA, LCD, and DLP) 3D printers.** Prepare models, generate supports, slice, preview every layer, and export the native file format selected by your printer profile. It runs offline on Windows and Linux.

![Preparing a model in MEAIS Lumislice](docs/images/prepare-model.png)

## Features

- **Desktop GUI:** a Dark Charcoal workspace for model preparation, support editing, slicing, layer inspection, print estimation, and export. English and Russian interfaces are included.
- **Printer profiles:** 198 built-in models from 25 vendors, plus custom printers and resin profiles. Display geometry, build volume, exposure, motion, and output format follow the selected profile.
- **Model preparation:** import STL, OBJ, 3MF, and GLB; move, rotate, scale, arrange, duplicate, mirror, repair, cut, lay flat, and fit to the build plate. Automatic orientation can optimize for support area, height, cross-section, protected faces, or a support-aware combination.
- **Automatic and manual supports:** Light, Medium, and Heavy profiles with pillar, branch, or tree structures, crosslinks, editable contacts, regional settings, and overhang/island analysis.
- **Hollowing and infill:** configurable wall thickness, three-axis lattice infill, automatic cavity drainage, and directed manual drain holes.
- **Slicing and preview:** multi-threaded CPU slicing, optional GPU slicing with automatic CPU fallback, 0.01–0.3 mm layers, anti-aliasing, blur, XY compensation, morphology, adaptive layers, and per-layer exposure/PWM edits.
- **Print estimates:** time, resin volume and weight, support volume, and material cost.
- **Native printer files:** CTB v4, encrypted CTB v5, CBDDLP, Anycubic archive and binary formats, Photon/Photon S/PHZ, CXDLP, CWS, GOO/PRZ, FDG, LGS, CRMASLICE, SLC, SVGX, WOW/FHD, QDX, and QDT. Writers cover 196 of 198 built-in defaults; the two CXLINE defaults are blocked. See [format limitations](docs/format-writer-limitations.md).
- **Projects:** save models, printer and resin choices, supports, platforms, and print settings in `.lmsproj` files.
- **CLI and automation:** batch slicing with `lumislice-cli`, structured `lumislice control` commands, and local Model Context Protocol (MCP) agent control for headless sessions or an explicitly enabled running GUI.

| Automatic supports | Print and export |
| --- | --- |
| ![Automatic supports on a model](docs/images/auto-supports.png) | ![Native printer-file export](docs/images/print-export.png) |

## Install

Download **MEAIS Lumislice 10.12.0** from the [v10.12.0 release](https://github.com/Mitroshenkov87/meais-lumislice/releases/tag/v10.12.0). The release also provides `SHA256SUMS.txt` for download verification.

### Windows

Download [`meais-lumislice-v10.12.0-windows-x86_64.zip`](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/meais-lumislice-v10.12.0-windows-x86_64.zip), extract it, and run `lumislice.exe`.

If SmartScreen appears, choose **More info → Run anyway**. For GPU setup, Remote Desktop, NVIDIA WDDM/TCC, and runtime notes, see [Windows GPU setup](docs/windows-gpu-setup.md).

### Linux

Download [`meais-lumislice-v10.12.0-linux-x86_64.tar.gz`](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/meais-lumislice-v10.12.0-linux-x86_64.tar.gz), then run:

```sh
tar xzf meais-lumislice-v10.12.0-linux-x86_64.tar.gz
cd meais-lumislice-v10.12.0-linux-x86_64
./lumislice
```

A Vulkan-capable graphics driver is required for the GUI. See the [full install and verification guide](docs/install-and-usage.md) for checksum commands and troubleshooting.

## Quick start

### GUI

1. Open `lumislice` or `lumislice.exe`. Add a model with **Add model**, or drag an STL, OBJ, 3MF, or GLB file into the window.
2. Select your printer and resin. Use **Auto-orient**, **Lay flat on plate**, and the transform tools to position the model.
3. Optionally hollow the model and add drain holes.
4. Choose **Auto-supports**, inspect overhangs, and adjust support points if needed.
5. Review **Print settings** and **Advanced**, including the `Auto`, `CPU`, or `GPU` slicer backend.
6. Choose **Slice**, inspect layers and the estimate, then open **Print** and export the printer file.
7. Save the scene with **Ctrl+S** before closing.

The portable archives include sample models under `samples/`. To open one at startup:

```sh
# Windows PowerShell
.\lumislice.exe --open .\samples\cube.stl

# Linux
./lumislice --open samples/cube.stl
```

### CLI

List printer profiles:

```sh
lumislice-cli --list-printers
lumislice-cli --list-printers Elegoo
```

Slice a model with a printer profile, support-aware orientation, medium supports, and automatic backend selection:

```sh
lumislice-cli model.stl model.ctb --printer "Elegoo Mars 3 Pro" --orientation-objective support_aware --supports medium --slicer auto --layer-height 0.05
```

Hollow a model and force CPU slicing:

```sh
lumislice-cli model.stl hollow.ctb --printer "Elegoo Mars 3 Pro" --hollow --wall-thickness 2 --drain-hole-diameter 5 --infill-density 30 --slicer cpu
```

On Windows, use `lumislice-cli.exe`. Run `lumislice-cli --help` for all geometry, exposure, support, layer, output-format, and backend options. See the [CLI guide](docs/cli.md) for encrypted CTB, benchmarks, projects, and structured control examples.

## Documentation

- [User Guide (English, Markdown)](docs/USER_GUIDE.md)
- [User Guide (PDF, EN), v10.12.0](https://mitroshenkov87.github.io/meais-lumislice/MEAIS-Lumislice-v10.12.0-User-Guide.pdf) ([release asset](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/MEAIS-Lumislice-v10.12.0-User-Guide.pdf))
- [User Guide (PDF, RU), v10.12.0](https://mitroshenkov87.github.io/meais-lumislice/MEAIS-Lumislice-v10.12.0-User-Guide-RU.pdf) ([release asset](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/MEAIS-Lumislice-v10.12.0-User-Guide-RU.pdf))
- [Installation, verification, usage, and uninstall](docs/install-and-usage.md)
- [Windows GPU setup](docs/windows-gpu-setup.md)
- [Command-line slicer](docs/cli.md)
- [MCP and agent control](docs/agent-control.md)
- [Supported printers](docs/supported-printers.md)
- [Format writer limitations](docs/format-writer-limitations.md)
- [Architecture](docs/architecture.md)
- [Changelog](CHANGELOG.md)

## Build from source

Install the stable [Rust toolchain](https://rustup.rs). On Linux, also install `pkg-config`, `libwayland-dev`, and `libxkbcommon-dev`.

```sh
git clone https://github.com/Mitroshenkov87/meais-lumislice.git
cd lumislice
cargo run --release -p lumislice-gui -- --open assets/cube.stl
cargo run --release -p lumislice-cli -- --help
cargo test --workspace
```

## Support

**TRON (TRC-20) · USDT or TRX**

```text
TYveZBXaSpM4FEHa6iGrc7A6zuLfS4z3x6
```

Donations go to AI tokens used to develop the app.

## License

MEAIS Lumislice is licensed under [Apache 2.0-NC](LICENSE) ([no-claude.com](https://no-claude.com/)).

[![declauded](https://raw.githubusercontent.com/delip/declauded/main/declauded.svg)](https://github.com/delip/declauded)
