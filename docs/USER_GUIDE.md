# MEAIS Lumislice User Guide (10.12.0, wip)

This guide covers **MEAIS Lumislice 10.12.0** on the `wip` branch: preparing resin (MSLA / LCD / DLP) models, supports, hollowing, slicing, previewing layers, and exporting native printer files on Windows and Linux. UI labels match the English interface.

## Contents

- [1. Installation](#1-installation)
- [2. The workspace](#2-the-workspace)
- [3. Importing models](#3-importing-models)
- [4. Orientation and positioning](#4-orientation-and-positioning)
- [5. Supports](#5-supports)
- [6. Hollowing and drain holes](#6-hollowing-and-drain-holes)
- [7. Slicing, preview and exporting resin formats](#7-slicing-preview-and-exporting-resin-formats)
- [8. CLI and automation](#8-cli-and-automation)
- [9. About, License and Support](#9-about-license-and-support)
- [10. Prebuilt wip binaries from GitHub Actions](#10-prebuilt-wip-binaries-from-github-actions)

## 1. Installation

Official release packages for 10.12.0 are on the [v10.12.0 release page](https://github.com/Mitroshenkov87/meais-lumislice/releases/tag/v10.12.0). Full installation, verification, and uninstall notes are in [install-and-usage.md](install-and-usage.md).

### Windows (10 / 11, x86_64)

- **Installer:** download `lumislice-v10.12.0-windows-x86_64-setup.exe` (or `lumislice-<label>-windows-x86_64-setup.exe` for wip builds) and run it. The installer creates Start Menu and optional desktop shortcuts, associates `.lmsproj` project files, and installs per user by default with an option for all users.
- **Portable zip:** download `meais-lumislice-v10.12.0-windows-x86_64.zip` (`meais-lumislice-<label>-windows-x86_64.zip` for wip builds), right-click and choose **Extract All**, then run `lumislice.exe` inside the extracted folder. No installation is required.

Packages are not code-signed. If Windows SmartScreen shows **Windows protected your PC**, choose **More info**, then **Run anyway**.

For vendor GPU drivers, NVIDIA WDDM vs TCC mode, Remote Desktop software-adapter limits, Visual C++ runtime notes, and slicer backends, see [windows-gpu-setup.md](windows-gpu-setup.md). Do not pack the executables with UPX or similar packers.

### Linux (x86_64)

Download `meais-lumislice-v10.12.0-linux-x86_64.tar.gz` (`meais-lumislice-<label>-linux-x86_64.tar.gz` for wip builds) and run:

```sh
tar xzf meais-lumislice-v10.12.0-linux-x86_64.tar.gz
cd meais-lumislice-v10.12.0-linux-x86_64
./lumislice
```

The GUI requires a working graphics stack and a **Vulkan-capable graphics driver** (on Debian/Ubuntu install `mesa-vulkan-drivers` for Mesa, or your vendor's driver). Releases and wip builds also provide `.AppImage` and `.deb` packages; see [install-and-usage.md](install-and-usage.md) for details.

### Checksum verification

Official release downloads can be verified against `SHA256SUMS.txt` on the release page (`sha256sum -c SHA256SUMS.txt --ignore-missing` on Linux, or `Get-FileHash` in PowerShell). Commands are listed in [install-and-usage.md](install-and-usage.md#verify-sha-256). Note that GitHub Actions workflow artifacts are unsigned CI uploads and do not ship a `SHA256SUMS.txt` file.

## 2. The workspace

MEAIS Lumislice uses the **Dark Charcoal** theme by default. The window title bar shows **MEAIS Lumislice** and the version, with **Dark Charcoal** and the version on the top right.

- **Menu bar:** **File**, **Edit**, **View**, **Printer**, and **Help**. Use **View → Interface language** to switch between English and Russian; project saving is under **File** (**Save project**, **Save project as…**, **Open project…**).
- **Top workspace tabs:** **Prepare**, **Preview**, and **Print**. The right-hand panel follows the active tab.
- **Toolbar:** below the menu bar, with the platform selector (**Platform 1**), project/open and arrange actions, undo/redo, collision detection, and buttons to toggle the panels (**Show models** / **Hide models**, **Show settings** / **Hide settings**). Extra tools that do not fit are grouped under **More tools**.
- **Models panel (left):** lists scene objects (**Models**), **Add model**, **Manage models**, **Duplicate**, **Delete**, **Auto-orient**, alignment (**Align selected**: Left, Right, Front, Back, Center, Bottom), distribution, array copy, and export of prepared meshes.
- **3D viewport (center):** shows the printer's build volume and grid at real scale. Controls: LMB selects, RMB orbits, MMB pans, mouse wheel zooms. The floating toolbar on the left edge switches between **Move**, **Rotate** (15° snap), **Scale** (also Ctrl + mouse wheel), mirror, and plate tools.
- **Right panel (Prepare):** workflow hint *Models > orient > supports > hollow > slice > export or print*, **Printer** selector, **Custom printer**, **Custom resin profile**, **Exposure calibration**, **Create cavity**, **Auto-supports**, **Slice**, **Estimate**, **Print settings**, and **Advanced** (including **Slicer backend**: `Auto`, `CPU`, or `GPU`). Expand **Printer and resin** for print parameters such as layer height, exposure time, bottom layers, transition layers, lift/retract speeds, and light-off delay.
- **Status bar (bottom):** viewport hints, support point count, operation status (for example, slicing backend and fallback information after slicing), and **Agent control**.

![Preparing a model in Dark Charcoal](images/prepare-model.png)

## 3. Importing models

Supported 3D formats: **STL, OBJ, 3MF, and GLB**.

- Click **Add model** in the left panel (or toolbar) and pick one or more files. The file picker tooltip also allows inspecting an already sliced printer file.
- Or drag and drop STL, OBJ, 3MF, or GLB files directly into the window.
- By default **Auto-orient on import** (in the **View** menu) turns each newly opened model to reduce overhangs and layer count; disable it there if you want the original orientation.
- The portable archives include sample models in `samples/` (`cube.stl`, `overhang.stl`, `scorpion-girl-1to20.stl`).

Open a model at startup from a terminal with `--open`:

```powershell
# Windows (from the extracted portable directory)
.\lumislice.exe --open .\samples\cube.stl
```

```sh
# Linux
./lumislice --open samples/cube.stl
```

The environment variable `LUMISLICE_OPEN=/path/to/model.stl` does the same when `--open` is not passed.

## 4. Orientation and positioning

Select a model in the viewport or in the **Models** list (LMB active model, Ctrl+LMB toggle selection, Shift+LMB range).

- **Auto-orient:** finds an orientation with smaller overhang area and fewer supports. Choose the strategy in **Orientation objective** on the left panel:
  - **Balanced** (default)
  - **Minimum support area**
  - **Minimum height**
  - **Minimum cross-section**
  - **Preserve protected face** (with **Protected face normal X/Y/Z**)
  - **Custom weights** (weights for supports, height, and cross-section)
  - **Support-aware** (searches candidates using support and peel estimates)
- **Lay flat on plate:** lowers the model so its lowest point sits at Z = 0. Use **Select base face** and click a model face to point that face downward onto the plate.
- **Transforms:** use the **Move**, **Rotate**, and **Scale** gizmos in the viewport, or exact numeric fields under **Model transforms**: **Position, mm**, **Rotation, °**, **Scale, %** (negative scale mirrors an axis). Buttons include **Rotate 90°**, **Reset rotation**, **Original scale**, and **Mirror** (X/Y/Z).
- **Fit to plate:** scales (preserving proportions), centers, and lowers a model that exceeds the build volume. Slicing is blocked while a model exceeds the build volume until you fit or reposition it.
- **Multiple models:** **Arrange** packs models with configurable spacing and rotation step, **Duplicate** copies selected models, **Stacked printing** / **Pack in 3D** nests multiple floors with spacers, and **Detect collisions** highlights intersecting or contained models.

## 5. Supports

Open the **Supports** section in the **Prepare** panel.

- **Automatic supports:** choose **Support profile** — **Light**, **Medium**, or **Heavy** (contact and pillar diameters) — and **Support structure**: **Pillars**, **Branches**, or **Tree** (plus optional **Crosslinks**). Click **Auto-supports** to generate supports in the background; manual support points are preserved. **Remove supports** clears both automatic and manual supports on the active model. Advanced support settings include the **Overhang angle threshold, °** (faces within that angle from vertical get supports).
- **Manual supports:** enable **Manual supports**, then click on the model to add a support, click a marker to remove it, and drag a marker to move it. The bottom status bar shows the live hint: *LMB on model: add · LMB on marker: remove · drag marker: move · RMB: orbit camera*.
- **Overhang and island inspection:** turn on **Show overhangs** (under **Model analysis**) to color problem areas directly on the model: overhanging faces in **orange**, islands in **red**, and sealed suction-risk cavities in **cyan**. Adjust **Overhang angle threshold, °** to change sensitivity, then regenerate or touch up supports.

![Automatic supports in Dark Charcoal](images/auto-supports.png)

## 6. Hollowing and drain holes

Hollowing saves resin and reduces peel forces on solid models. Open the **Hollowing** section in **Prepare** (or click **Create cavity** on the Prepare panel).

1. Set **Wall thickness, mm** (typical resin print walls are around 2 mm, adjusted for model size).
2. Enable **Drain holes** and set **Hole diameter, mm** so resin can escape and avoid suction cupping. Automatic drainage creates a hole at the lowest point of each cavity.
3. Optionally set **Lattice infill, %** (three-axis internal lattice; `0` leaves an empty cavity) with **Lattice pattern** and **Cell size, mm (0 = auto)**.
4. Click **Create cavity** to apply hollowing to the selected model (or enable **Create cavity during preparation** in **Prepare for print**).
5. For **manual / directed drain holes**, set **Drain center X/Y/Z, mm**, **Drain direction X/Y/Z**, and **Drain length, mm**, then click **Add drain** — or click **Place drain on surface** and pick a spot on the model.

To undo hollowing geometry and go back to the original mesh, use **Clear hollowing and restore source mesh**.

<!-- SCREENSHOT-PLACEHOLDER: windows-en/06-hollowing-drain-holes.png (capture on the physical Windows machine, English UI, Dark Charcoal) -->
*Screenshot placeholder: Hollowing section with wall thickness, lattice infill, and drain holes controls, English UI, Dark Charcoal (to be captured on the physical Windows machine).*

## 7. Slicing, preview and exporting resin formats

### Slice and print settings

1. Review **Print settings** and **Advanced**: layer height (**Layer height, mm**, 0.01–0.3 mm), exposure time (**Exposure time, s**), **Bottom layers** and **Bottom exposure time, s**, **Transition layers**, lift/retract speeds and heights, **Light-off delay, s**, anti-aliasing (**Anti-aliasing level**), and blur (**Blur level**). Defaults come from the selected **Printer** and **Resin profile**; **Reset settings** restores them. Use **Save resin profile** or **Save layer-height variant** to store custom resin presets.
2. Set **Slicer backend** (under **Advanced**): **Auto** (prefers a hardware GPU, falls back to CPU), **CPU** (multi-threaded CPU only), or **GPU** (requires a hardware GPU). On Windows RDP sessions with software adapters, **Auto** falls back to CPU automatically.
3. Set **Slice scope** (**Active model only** or **All models**) and click **Slice**.
4. After slicing, open **Estimate** to check **Print time**, **Resin volume**, **Support volume**, **Weight**, and **Cost** (cost uses bottle price/volume, resin density, and currency settings).

### Preview tab layer inspection

Switch to the **Preview** workspace tab. Use **Layer preview** (vertical slider or layer number entry) to step through individual layers and verify supports, islands, and cross-sections. The layer number and Z height are shown alongside the layer view.

<!-- SCREENSHOT-PLACEHOLDER: windows-en/04-preview-layers.png (capture on the physical Windows machine, English UI, Dark Charcoal) -->
*Screenshot placeholder: Preview tab layer view, English UI, Dark Charcoal (to be captured on the physical Windows machine).*

### Export from the Print tab

1. Open the **Print** workspace tab and expand **Export**.
2. Choose the output in **Export format**. The printer profile selects its native format automatically; formats declared by the profile and supported by a writer are listed.
3. Click **Export** to write the printer file.

Native formats from the project overview: **CTB v4, encrypted CTB v5, CBDDLP, Anycubic archive and binary formats, Photon/Photon S/PHZ, CXDLP, CWS, GOO/PRZ, FDG, LGS, CRMASLICE, SLC, SVGX, WOW/FHD, QDX, and QDT**. Writers cover 196 of the 198 built-in printer defaults; the two CXLINE defaults are explicitly blocked. Details and per-format caveats are in [format-writer-limitations.md](format-writer-limitations.md), and printer profiles in [supported-printers.md](supported-printers.md).

![Export on the Print tab](images/print-export.png)

### Projects (.lmsproj)

Press **Ctrl+S** (or **File → Save project**) to save the whole scene — models, printer and resin profiles, print settings, and supports — to a `.lmsproj` file. Use **Save project as…** for a new path and **Open project…** to load one (the Windows installer also associates `.lmsproj` files). Lumislice prompts about unsaved changes before closing.

## 8. CLI and automation

Portable archives ship the command-line slicer as `lumislice-cli` (`lumislice-cli.exe` on Windows); from a source build (`cargo run -p lumislice-cli`) the binary is named `lumislice`. Run `lumislice-cli --help` for every option. More examples are in [cli.md](cli.md).

### lumislice-cli examples

List all printer profiles or filter by vendor:

```sh
lumislice-cli --list-printers
lumislice-cli --list-printers Elegoo
```

Slice with a printer profile (name or id), support-aware orientation, medium supports, and automatic backend selection:

```sh
lumislice-cli model.stl model.ctb --printer "Elegoo Mars 3 Pro" --orientation-objective support_aware --supports medium --slicer auto --layer-height 0.05
```

Support levels are `light`, `medium`, and `heavy`. Hollow with 2 mm walls, 5 mm drain holes, and 30% lattice infill, forcing CPU slicing:

```sh
lumislice-cli model.stl hollow.ctb --printer "Elegoo Mars 3 Pro" --hollow --wall-thickness 2 --drain-hole-diameter 5 --infill-density 30 --slicer cpu
```

Write self-contained encrypted CTB v5 with `--format ctb-encrypted`. A completed slice reports the slicer backend (and `GPU adapter` or `GPU fallback` details when applicable).

### Headless GUI flags

The GUI binary also accepts headless batch flags, as exercised by the release CI smoke test:

```sh
# Linux
env -u DISPLAY -u WAYLAND_DISPLAY ./lumislice \
  --open assets/cube.stl --printer elegoo-mars-3-pro --lay-flat --supports light \
  --slice --layer-height 0.3 --export smoke-cube.ctb
```

```powershell
# Windows PowerShell
.\lumislice.exe --open assets\cube.stl --printer elegoo-mars-3-pro `
  --lay-flat --supports light --slice --layer-height 0.3 --export $env:TEMP\smoke-cube.ctb
```

Flags used: `--open <file>`, `--printer <id-or-name>`, `--lay-flat`, `--supports <light|medium|heavy>`, `--slice`, `--layer-height <mm>`, and `--export <out-file>`.

### MCP and structured control

Lumislice provides local Model Context Protocol (MCP) control and one-shot structured commands through `lumislice-cli` (also callable as `lumislice` from source builds):

```sh
lumislice-cli mcp --backend headless --project scene.lmsproj
lumislice-cli control printer.list '{"vendor":"Elegoo"}' --json
lumislice-cli control model.import '{"path":"model.stl","lay_flat":true}' --approve
```

To drive a running GUI, start it with `--agent-ipc` (or enable **Agent control** in the status bar) and connect with `--backend gui`. Read-only mode, endpoints, approvals, and the full tool list are documented in [agent-control.md](agent-control.md) and [cli.md](cli.md).

## 9. About, License and Support

Open **Help → About** to see:

- **Product and version:** **MEAIS Lumislice** with the version number (displayed as `10.12` for version `10.12.0`).
- **License:** under **License**, a clickable **Apache 2.0-NC** link opening [no-claude.com](https://no-claude.com/), next to the **declauded** badge (clicking the badge opens [github.com/delip/declauded](https://github.com/delip/declauded)). The full license text is in [LICENSE](../LICENSE).
- **Support:** a **Support** block labeled **TRON (TRC-20) · USDT or TRX** showing the wallet address with a **Copy** button (the button briefly changes to **Copied** after clicking):

```text
TYveZBXaSpM4FEHa6iGrc7A6zuLfS4z3x6
```

Donations go to AI tokens used to develop the app.

<!-- SCREENSHOT-PLACEHOLDER: windows-en/10-about-dialog.png (capture on the physical Windows machine, English UI, Dark Charcoal) -->
*Screenshot placeholder: Help > About dialog with version, Apache 2.0-NC license link, declauded badge, and TRON support wallet, English UI, Dark Charcoal (to be captured on the physical Windows machine).*

## 10. Prebuilt wip binaries from GitHub Actions

Development builds of the `wip` branch are built by GitHub Actions — you do not need to compile Rust locally.

1. Open the repository's **Actions** tab and select the **Artifacts** workflow (`.github/workflows/artifacts.yml`).
2. Pick a run for the `wip` branch (runs are triggered on pushes to `wip`, or manually via **Run workflow**).
3. On the run page, scroll to **Artifacts** and download `windows` (Windows x86_64 packages) or `linux` (Linux x86_64 packages).
4. Extract the downloaded artifact zip, then use the portable archive (`meais-lumislice-v…-wip-<sha>-windows-x86_64.zip` or `.tar.gz`) or the installer / `.deb` / AppImage inside it, following section 1.

These are development builds from a branch commit, not tagged releases; SmartScreen warnings on Windows still apply as in section 1.
