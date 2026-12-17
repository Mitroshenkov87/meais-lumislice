# Install and use MEAIS Lumislice

This guide covers the portable Windows and Linux packages for **MEAIS Lumislice 10.12.0**.

## Download

Open the [v10.12.0 release](https://github.com/Mitroshenkov87/meais-lumislice/releases/tag/v10.12.0) and download the archive for your system plus `SHA256SUMS.txt`:

- Windows: [meais-lumislice-v10.12.0-windows-x86_64.zip](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/meais-lumislice-v10.12.0-windows-x86_64.zip)
- Linux x86_64: [meais-lumislice-v10.12.0-linux-x86_64.tar.gz](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/meais-lumislice-v10.12.0-linux-x86_64.tar.gz)
- Checksums: [SHA256SUMS.txt](https://github.com/Mitroshenkov87/meais-lumislice/releases/download/v10.12.0/SHA256SUMS.txt)

Keep the archive and checksum file in the same directory.

## Verify SHA-256

### Windows PowerShell

For the Windows archive:

```powershell
$asset = 'meais-lumislice-v10.12.0-windows-x86_64.zip'
$expected = (Select-String -Path .\SHA256SUMS.txt -Pattern "$asset$").Line.Split()[0]
$actual = (Get-FileHash -Path ".\$asset" -Algorithm SHA256).Hash.ToLower()
$actual -eq $expected
```

The final command must print `True`.

### Linux

GNU `sha256sum` can check the downloaded archive while skipping other release assets listed in the checksum file:

```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
```

The archive must be reported as `OK`.

## Extract and run

### Windows

Right-click the ZIP and choose **Extract All**, or run:

```powershell
Expand-Archive .\meais-lumislice-v10.12.0-windows-x86_64.zip
cd .\meais-lumislice-v10.12.0-windows-x86_64
.\lumislice.exe
```

If SmartScreen appears, verify the checksum and choose **More info → Run anyway**. See [Windows GPU setup](windows-gpu-setup.md) for drivers, RDP, compiler runtime, and executable-packer notes.

### Linux

```sh
tar xzf meais-lumislice-v10.12.0-linux-x86_64.tar.gz
cd meais-lumislice-v10.12.0-linux-x86_64
./lumislice
```

The GUI needs a working graphics stack and a Vulkan-capable driver. On Debian or Ubuntu, the Mesa driver package is `mesa-vulkan-drivers`; NVIDIA, AMD, and Intel vendor drivers may be installed through your distribution instead.

## Prepare and export a model

1. Choose **Add model** or drag an STL, OBJ, 3MF, or GLB file into the GUI.
2. Select the printer and resin. Position the model with **Auto-orient**, **Lay flat on plate**, and the transform tools.
3. Optionally create a hollow cavity, choose an infill density, and add drain holes.
4. Choose **Auto-supports** and inspect the highlighted overhangs. Add, move, or remove support contacts as needed.
5. Review exposure, bottom layers, motion, anti-aliasing, and other settings under **Print settings** and **Advanced**.
6. Choose **Slice**. Inspect the layer preview and print estimate.
7. Open **Print**, select the native output format supplied by the printer profile, and export.
8. Press **Ctrl+S** to save the scene as a `.lmsproj` project.

The archive includes `samples/cube.stl` and `samples/overhang.stl`. Open a sample at startup with `.\lumislice.exe --open .\samples\cube.stl` on Windows or `./lumislice --open samples/cube.stl` on Linux.

## CLI examples

Use `lumislice-cli.exe` on Windows and `lumislice-cli` on Linux from the extracted directory. On Windows PowerShell and Linux, prefix the executable with `.\` or `./` respectively when the current directory is not on `PATH`.

List profiles and view every supported option:

```sh
lumislice-cli --list-printers
lumislice-cli --help
```

Slice with automatic GPU/CPU selection:

```sh
lumislice-cli model.stl model.ctb --printer "Elegoo Mars 3 Pro" --slicer auto --layer-height 0.05
```

Add support-aware orientation and medium supports:

```sh
lumislice-cli model.stl supported.ctb --printer "Elegoo Mars 3 Pro" --orientation-objective support_aware --supports medium
```

Hollow with 2 mm walls, 5 mm automatic drains, and 30% lattice infill:

```sh
lumislice-cli model.stl hollow.ctb --printer "Elegoo Mars 3 Pro" --hollow --wall-thickness 2 --drain-hole-diameter 5 --infill-density 30
```

Use `--slicer gpu` to require hardware GPU slicing or `--slicer cpu` to disable GPU initialization. A completed slice reports the selected backend, GPU adapter when applicable, layer count, and output path. See the [CLI guide](cli.md) for format selection, encrypted CTB, custom geometry, and benchmarks.

## MCP and agent control

Start a local headless MCP server:

```sh
lumislice-cli mcp --backend headless --project scene.lmsproj
```

For live GUI automation, enable agent IPC in Lumislice and connect the MCP client with `lumislice-cli mcp --backend gui`. The same operations are available as one-shot `lumislice-cli control` commands.

See [MCP and agent control](agent-control.md) for client configuration, Windows named pipes and Unix sockets, read-only mode, approvals, and the complete operation list.

## Uninstall

Close Lumislice and delete the extracted application directory. Your separately stored models, projects, and exported printer files remain in place. If you configured an MCP client, remove its Lumislice server entry as well.

## Troubleshooting

- **SmartScreen blocks the first launch:** verify `SHA256SUMS.txt`, then choose **More info → Run anyway**.
- **No hardware GPU found:** install the vendor driver and check the current session exposes the hardware adapter. NVIDIA cards must use WDDM rather than TCC. Use `--slicer auto` for automatic CPU fallback or `--slicer cpu` to select CPU directly. See [Windows GPU setup](windows-gpu-setup.md).
- **The GUI does not start on Linux:** confirm Vulkan drivers and the required desktop libraries are installed. Run `./lumislice` from a terminal to read the error.
- **The CLI command is not found:** run it from the extracted directory with `./lumislice-cli` or `.\lumislice-cli.exe`, or add that directory to `PATH`.
- **The output format is blocked:** the selected printer's declared writer may be unimplemented. Native writers cover 196 of 198 built-in defaults; see [format limitations](format-writer-limitations.md).
- **A model exceeds the build volume:** check the selected printer, then scale, orient, or arrange the model within the plate and build height.
- **An executable fails immediately after repacking:** use the original release binaries without UPX or another executable packer.
