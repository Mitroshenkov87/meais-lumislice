# Command-line slicer

The `lumislice-cli` package builds the `lumislice` command (installed as `lumislice-cli` by the Windows installer, the .deb and the portable archives). The examples below use `cargo run` from a source checkout.

## Run the sample cube

From the workspace root, slice the original 10 mm cube in `assets/cube.stl` to
unencrypted CTB v4 using small demo-printer settings:

```sh
cargo run --release -p lumislice-cli -- assets/cube.stl cube.ctb --resolution-x 64 --resolution-y 64 --display-mm-x 12.8 --display-mm-y 12.8 --machine-z 20
```

Expected output summary:

```text
Layers: 200
Output size: 68605 bytes
Output: cube.ctb
```

The default layer height is 0.05 mm, normal exposure is 2.5 s, bottom exposure
is 30 s, and the first 5 layers are bottom layers. The demo resolution and display dimensions keep this example fast.
Run `cargo run -p lumislice-cli -- --help` for every option, including `--format cbddlp`.

## Printer database

The embedded database contains 198 printer models from 25 vendors. Each entry stores display resolution and size, build height, mirror mode, output format, source information, and available print defaults. Manufacturer pages and reference slicer 1.4.1 machine presets provide the source data.

List every printer, or filter by vendor:

```sh
cargo run -p lumislice-cli -- --list-printers
cargo run -p lumislice-cli -- --list-printers Elegoo
```

Select a printer by id or by its vendor and model. Names are case-insensitive and spaces, dashes, and underscores are interchangeable:

```sh
cargo run --release -p lumislice-cli -- assets/cube.stl cube.ctb --printer "Elegoo Mars 5 Ultra"
```

The printer entry supplies machine geometry, output format, and available exposure, motion, and resin defaults. Explicit options such as `--resolution-x`, `--exposure`, and `--format` override the selected entry. Native writers cover 196 of the 198 default profiles; the 2 `cxline` defaults remain explicitly blocked. `--format` accepts implemented suffixes declared by the selected printer, including the Photon's `pws` alternate and the Shuffle/Shuffle XL `slc` alternate. Undeclared or unimplemented formats fail before model loading and slicing.

Read the machine profile from any implemented sliced-file reader, including CTB, encrypted CTB, CBDDLP, Anycubic, CXDLP, CWS, GOO/PRZ, FDG, LGS, printer ZIP, SVGX, WOW/FHD, and QDX files:

```sh
cargo run --release -p lumislice-cli -- assets/cube.stl cube.ctb --printer-file existing.ctb
```

## Hollowing and drain holes

Hollow the model with a 2 mm wall and automatically add a 5 mm vertical drain hole at the lowest point of each enclosed cavity before slicing:

```sh
cargo run --release -p lumislice-cli -- assets/cube.stl hollow-cube.ctb --hollow --wall-thickness 2 --drain-hole-diameter 5 --resolution-x 64 --resolution-y 64 --display-mm-x 12.8 --display-mm-y 12.8 --machine-z 20
```

`--infill-density` sets the three-axis lattice density as a percentage when hollowing; `0` leaves the cavity empty (default: `0`). The mesh pipeline performs hollowing, lattice generation, and drain-hole subtraction before layer generation.

Add medium supports using the embedded support profiles:

```sh
cargo run --release -p lumislice-cli -- model.stl supported.ctb --supports medium
```

`light` and `heavy` select the corresponding profile dimensions. `--support-overhang-angle <degrees>` overrides the profile threshold: downward-facing surfaces within that angle from vertical are supported, while shallower overhangs are skipped. The same value is exposed in the GUI's advanced support profile and through `supports.get_settings` / `supports.set_settings` in control and MCP.

Auto-orient before support generation with `--orientation-objective <objective>`. Objectives are `balanced` (default), `support_area`, `minimum_height`, `minimum_cross_section`, `protected_face`, `weighted`, and `support_aware` (`support-aware` is also accepted). For example:

```sh
cargo run -p lumislice-cli -- model.stl supported.ctb --orientation-objective support_aware --supports medium
```

Support-aware search estimates contacts, coarse support-column volume, visible/protected contacts, peel cross-section, and height for the best 16 candidates from the existing heuristic. The output reports the chosen rotation and support estimate. The same objective is available through `model.auto_orient` with `objective: "support_aware"`, optional `protected_face_normal`, and support/height/section weights.

### Support benchmark

Time support contacts, branch routing, and optional solid generation independently of slicing and file export:

```sh
cargo run -p lumislice-cli -- bench-supports model.stl --level medium --layer-height 0.05 --structure pillars --geometry
```

`--skip-layer-islands` measures only connected-component/overhang contacts. `--structure branches` or `tree` exercises collision-indexed routing. `--printer <id>` selects the printer's display geometry, and `--world` applies the production center/drop-on-plate preparation. The output includes contact mix, close-pair statistics, and segment counts so comparisons can verify equivalent coverage work.

## Encrypted CTB

Use `--format ctb-encrypted` to write a self-contained encrypted CTB v5 file that
UVtools (and the reference slicer) can open without a user-supplied key file:

```sh
cargo run --release -p lumislice-cli -- assets/cube.stl encrypted.ctb --format ctb-encrypted --resolution-x 1620 --resolution-y 2560 --display-mm-x 82.62 --display-mm-y 130.56 --machine-z 160 --bottom-exposure 35
```

The public UVtools-compatible derivation is the default. `--encryption-material`
is an optional override for advanced callers, not a requirement. Anti-alias level,
resin density, and resin price are configurable with `--anti-alias-level`,
`--resin-density`, and `--resin-cost-per-kg`.

## Stateful MCP and structured agent control

Start a headless Model Context Protocol server, optionally opening a project, or attach to a running GUI:

```sh
cargo run -p lumislice-cli -- mcp --backend headless
cargo run -p lumislice-cli -- mcp --backend headless --project scene.lmsproj
cargo run -p lumislice-cli -- mcp --backend gui --endpoint /tmp/lumislice-agent/agent.sock
cargo run -p lumislice-cli -- mcp --backend gui --endpoint /tmp/lumislice-agent/agent.sock --read-only
```

The server uses newline-delimited JSON-RPC over stdin/stdout and supports MCP `initialize`, `tools/list`, `tools/call`, `resources/list`, `resources/read`, progress/cancellation notifications, and the `lumislice://session/state` resource. The global registry has 109 tools; headless discovery advertises 100, while GUI discovery is scoped to live operations and read-only mode. Coverage includes project/model/settings, mesh preparation, supports, slicing/export, layer editing and PNG I/O, custom profiles, calibration, network devices, and photo generation. Revisions and request IDs protect against stale or repeated mutations.

A typical MCP client configuration is:

```json
{
  "mcpServers": {
    "lumislice": {
      "command": "/usr/local/bin/lumislice",
      "args": ["mcp", "--backend", "headless"]
    }
  }
}
```

Add `"--project", "/path/to/scene.lmsproj"` to open a project, or replace the backend arguments with `"--backend", "gui", "--endpoint", "/path/to/lumislice-gui.sock"` for a running GUI.

Long operations return an `operation_id`. Use `operation.wait`, `operation.status`, and `operation.cancel`. Existing output, printer upload, and model installation require fresh single-use approval through the `lumislice/confirm` JSON-RPC method. Attached-GUI `model.delete` and `supports.clear` calls wait for an approve/deny decision in the running GUI. `generation.list_models` exposes the signed catalog and installed state; `generation.download_model` performs confirmed, hash-verified installation through the shared MDL store. See `agent-control.md` for the exact safety contract and the explicitly unavailable text-generation capability.

Every MCP tool has an equivalent one-shot CLI command through the shared headless dispatcher:

```sh
cargo run -p lumislice-cli -- control session.info --json
cargo run -p lumislice-cli -- control printer.list '{"vendor":"Elegoo"}' --json
cargo run -p lumislice-cli -- control model.import '{"path":"assets/cube.stl","lay_flat":true}'
cargo run -p lumislice-cli -- control job.slice '{}'
cargo run -p lumislice-cli -- control project.save_as '{"path":"scene.lmsproj"}'
cargo run -p lumislice-cli -- control generation.list_models
cargo run -p lumislice-cli -- control gui.get_state --backend gui
cargo run -p lumislice-cli -- control gui.set_tab '{"tab":"preview"}' --backend gui
```

`control` waits for supervised workers automatically. `--project` opens an existing headless project, `--backend gui --endpoint <path>` attaches to a running GUI, and `--read-only` restricts discovery and dispatch to read-only tools. `--wait-ms` changes the wait limit. `--json` emits a compact result on stdout and JSON errors on stderr with a nonzero exit status. `--approve` explicitly approves a returned headless overwrite/destructive-action challenge; attached-GUI deletion and support clearing use the GUI approval dialog instead. MCP and CLI share backend dispatch, tool schemas, result envelopes, and errors. Registry tests fail if an MCP tool loses its CLI mapping or an attached GUI omits a `gui.*` tool/schema.

## Desktop GUI from the command line

Run the desktop application with an STL, OBJ, or 3MF model selected at startup:

```sh
cargo run -p lumislice-gui -- --open assets/cube.stl
```

For automated screenshot runs, `LUMISLICE_OPEN=/path/to/model.stl` provides the same autoload behavior. The command-line option takes precedence over the environment variable.

Enable same-user local agent IPC only when needed:

```sh
cargo run -p lumislice-gui -- --agent-ipc /tmp/lumislice-agent/agent.sock --open assets/cube.stl
cargo run -p lumislice-gui -- --agent-ipc /tmp/lumislice-agent/agent.sock --agent-read-only
```

`--agent-ipc` without a path uses the default Unix runtime-directory endpoint or `\\.\pipe\lumislice-agent` on Windows. The GUI shows an **Agent active** indicator and a **Disconnect agent** action. Unix sockets, Windows named pipes with a current-user-only ACL, and application-only screenshot capture are implemented. Windows physical acceptance remains a release task.
