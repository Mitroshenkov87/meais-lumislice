# MEAIS Lumislice

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/branding/lumislice-lockup-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/branding/lumislice-lockup-light.png">
    <img src="assets/branding/lumislice-lockup-light.png" alt="MEAIS Lumislice" width="480">
  </picture>
</p>

<p align="center">
  <b>English</b> · <a href="README.ru.md">Русский</a>
</p>

<p align="center">
  <b>Website: <a href="https://mitroshenkov87.github.io/meais-lumislice/">mitroshenkov87.github.io/meais-lumislice</a></b> — download, install guide and screenshots
</p>

<p align="center">
  <a href="https://github.com/Mitroshenkov87/meais-lumislice/releases"><img alt="Download" src="https://img.shields.io/github/v/release/Mitroshenkov87/meais-lumislice?label=download&color=7b3fa0"></a>
  <a href="https://github.com/Mitroshenkov87/meais-lumislice/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Mitroshenkov87/meais-lumislice/actions/workflows/ci.yml/badge.svg"></a>
  <img alt="License" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue">
</p>

**MEAIS Lumislice is a free, open-source slicer for resin (MSLA / LCD / DLP) 3D printers.** Pick your printer from a built-in list of 198 models, load a model, add supports, slice, and save a file your printer reads. No accounts, no telemetry, runs offline on Windows and Linux.

![MEAIS Lumislice main window](docs/screenshots/01-main-en.png)

> MEAIS Lumislice slices and exports real print files. As with any slicer, watch the first layers of your first print. Bug reports are welcome in [Issues](https://github.com/Mitroshenkov87/meais-lumislice/issues).

## Features

- **Plug and print.** 198 printers from 25 vendors are built in, with the real display size, resolution, build height and sensible exposure and motion defaults. The build plate in the 3D view matches the selected printer exactly. Not on the list? Create a **custom printer** and save its profile.
- **Edit models in 3D.** Open STL, 3MF, OBJ and GLB. Move, rotate (15° snapping), scale, lay flat, auto-orient (also right after opening a model), fit to plate, arrange several models, duplicate, undo and redo.
- **Make hollow.** Hollow a model with a chosen wall thickness and automatic drain holes.
- **Supports.** One-click automatic supports (light, medium, heavy), plus manual points you can add, drag and remove. An overhang and island analysis highlights problem areas in the 3D view.
- **Slice and preview.** Slice at 0.01–0.3 mm layers with anti-aliasing and blur options, then scrub through every layer in the layer preview.
- **Print estimate.** Print time, resin volume and weight, support volume and cost, from your bottle price and resin density.
- **Print settings.** Exposure, bottom layers, transition layers, lift height and speed, retract speed and light-off delay, with printer and resin profiles.
- **Export the file your printer expects.** Native writer/reader coverage for 196 of 198 built-in printers, including CTB (v4/v5), CBDDLP, Anycubic, Photon/PHZ, CXDLP, CWS, GOO/PRZ, FDG/LGS, CRMASLICE, SLC, SVGX, WOW/FHD, QDX and QDT. The 2 CXLINE defaults are explicitly blocked; physical Carima CRMASLICE and Phrozen SLC acceptance is unverified. See [format limitations](docs/format-writer-limitations.md).
- **Projects.** Save and reopen everything (models, printer, settings, supports) as `.lmsproj`, with recent files and a prompt before you lose changes.
- **Russian and English interface**, switched from *View → Interface language*, and a dark theme.
- **Command-line slicer** (`lumislice-cli`) for scripts and batch jobs.

| Automatic supports | Print settings |
| --- | --- |
| ![The model in 3D with automatic supports](docs/screenshots/02-supports-en.png)<br>**The model in 3D with supports.** The purple columns hold the figure up while it prints. | ![Print settings](docs/screenshots/03-print-settings-en.png)<br>**Print settings.** Layer height, exposure time and lift, with sensible defaults for your printer. |
| **Done, with an estimate** | **Layer view** |
| ![Estimate after slicing](docs/screenshots/05-done-estimate-en.png)<br>**Done.** Print time, resin amount and cost. The picture is a layer as the printer screen will expose it. | ![Layer view](docs/screenshots/06-layer-en.png)<br>**Layer view:** one slice of the model as the printer screen will expose it. White cures, black stays liquid. The small 3D view shows where this layer sits. |
| **Export** | |
| ![Export to .ctb](docs/screenshots/07-export-en.png)<br>**Export.** Save the file your printer reads, here a `.ctb`. | |

**Bonus:** the scorpion-girl figure from the screenshots, STL at 1:20 scale — [download](https://github.com/Mitroshenkov87/meais-lumislice/releases/latest/download/scorpion-girl-1to20.stl).


## Download and install

Get the latest build from the **[Releases page](https://github.com/Mitroshenkov87/meais-lumislice/releases)**. Every file has a checksum in `SHA256SUMS.txt`.

### Windows 10 / 11 (64-bit)

**Installer (recommended).** Download `lumislice-<version>-windows-x86_64-setup.exe` and run it. It adds Start-menu and desktop shortcuts, associates `.lmsproj` project files, and can be removed from *Settings → Apps*. It installs for the current user by default; the dialog offers an all-users install.

**Portable.** Download `lumislice-<version>-windows-x86_64.zip`, unzip it anywhere and run `lumislice.exe`. No installation needed.

> **Windows SmartScreen.** The builds are not code-signed, so Windows may show *"Windows protected your PC"* the first time. Click **More info**, then **Run anyway**. You can compare the file with `SHA256SUMS.txt` first (`Get-FileHash .\lumislice-*-setup.exe`).

### Linux (x86_64)

A Vulkan-capable graphics driver is required (on most desktops it is already installed; otherwise install `mesa-vulkan-drivers` or your GPU vendor's driver).

**AppImage** (any distribution):

```sh
chmod +x lumislice-<version>-linux-x86_64.AppImage
./lumislice-<version>-linux-x86_64.AppImage
```

**Debian / Ubuntu (.deb):**

```sh
sudo apt install ./lumislice_<version>_amd64.deb
lumislice
```

**Portable archive:** `tar xzf lumislice-<version>-linux-x86_64.tar.gz`, then run `./lumislice` from the extracted folder.

The `.deb` also installs the command-line slicer as `lumislice-cli`.

## Quick start: your first print

1. **Open a model.** *File → Add model*, the **Add model** button, or drag an STL / 3MF / OBJ / GLB into the window. Two samples (`cube.stl`, `overhang.stl`) are attached to every release.
2. **Choose your printer** in the right-hand **Printer** list (filter by vendor). The plate in the 3D view changes to its real size. If the model does not fit, use **Fit to plate**.
3. **Orient the model.** A new model is turned right away so it needs fewer supports and layers (turn this off in the *View* menu). **Auto-orient** picks the angle again, **Lay flat on plate** drops the model; use the move / rotate / scale tools on the left of the 3D view.
4. *(Optional)* **Make hollow** to save resin, with drain holes.
5. Press **Auto-supports**. Switch on **Show overhangs** to see anything that still needs help, and add or move support points by hand if needed.
6. Check **Advanced** for exposure, bottom layers and lift settings. The printer and resin profiles already provide defaults.
7. Press **Slice**. When it finishes, the **Estimate** shows print time, resin and cost, and the layer view lets you check every layer.
8. Press **Export** (the arrow in the toolbar) and save the file in your printer's format.
9. Copy the file to a USB stick (or send it over your printer's network), and print.

Press **Ctrl+S** at any time to save the whole scene as a project.

## Supported printers and formats

198 printer models from 25 vendors, including Anycubic, Elegoo, EPAX, Phrozen, Creality, Carima, Nova3D, Peopoly, QIDI, Uniformation, Voxelab, Flashforge, Longer 3D and more. See the **[full list](docs/supported-printers.md)**, or run `lumislice-cli --list-printers`.

| Format family | Used by | Write/read |
| --- | --- | --- |
| CTB v4, encrypted CTB v5, CBDDLP | Chitu-mainboard printers | yes |
| `pm4u`, `pm7`, `pm7m`, `pwsz`, `pp1`, `pp1m` | Anycubic archive profiles | yes |
| `pws` and other declared Anycubic binary suffixes | Anycubic binary profiles and the Photon alternate | yes |
| Photon, Photons, PHZ, CXDLP, CXDLPv4 | Anycubic/Creality profiles | yes |
| CWS, printer ZIP, GOO, PRZ, FDG, LGS | Other declared vendor profiles | yes |
| SVGX, WOW, FHD, QDX, QDT | Flashforge, SparkMaker, and EMAKE3D profiles/alternates | yes |

For each printer with an implemented writer, MEAIS Lumislice picks a matching format automatically. Native coverage is 196 of 198 profiles; the remaining 2 CXLINE defaults are blocked until their formats are specified. The declared Phrozen SLC alternate is implemented, with physical printer acceptance still unverified.

## Build from source

Requires the stable [Rust toolchain](https://rustup.rs). On Linux also install `pkg-config`, `libwayland-dev` and `libxkbcommon-dev`.

```sh
git clone https://github.com/Mitroshenkov87/meais-lumislice.git
cd lumislice
cargo run --release -p lumislice-gui -- --open assets/cube.stl   # desktop app
cargo run --release -p lumislice-cli -- --help                   # command-line slicer
cargo test --workspace
```

See [docs/cli.md](docs/cli.md) for command-line examples and [docs/architecture.md](docs/architecture.md) for how the workspace is organised:

- `lumislice-core` — printer database, machine profiles, layers and geometry
- `lumislice-fileformats` — readers and writers for printer file formats
- `lumislice-slice` — mesh → contours → layer images
- `lumislice-mesh-ops` — hollowing and drain holes
- `lumislice-supports` — automatic supports
- `lumislice-cli` — command-line slicer
- `lumislice-gui` — desktop application (egui / wgpu)

Release packages (Windows installer, portable zip, AppImage, `.deb`, `tar.gz`) are built by [GitHub Actions](.github/workflows/release.yml) whenever a `v*` tag is pushed.

## Known issues

Known issues in 10.11 are listed in the [changelog](CHANGELOG.md#known-issues):

- Auto supports are too dense on detailed figures (about 700 on the bonus model) and can hide the model in the 3D view.
- Auto-orientation may leave a standing figure upright when a 30–45° tilt would print better; rotate manually if needed.
- The Windows installer is built and tested in CI but not yet confirmed on a physical Windows PC.

## License

MEAIS Lumislice is licensed under either of **MIT** ([LICENSE-MIT](LICENSE-MIT)) or **Apache License 2.0** ([LICENSE-APACHE](LICENSE-APACHE)) at your option. Third-party open-source components keep their own licenses.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
