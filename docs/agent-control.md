# AI-agent control: MCP and live GUI automation

This is a design for complete, structured control of Lumislice by a local AI agent. It covers the same operations as the GUI and CLI, adds live observation of a running GUI, and makes destructive output and printer transmission explicitly confirmed actions.

The protocol baseline is the [Model Context Protocol stdio transport](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports) and [tool interface](https://modelcontextprotocol.io/specification/2025-06-18/server/tools): newline-delimited JSON-RPC over stdin/stdout, discoverable `inputSchema`/`outputSchema`, structured results, progress, and cancellation. Logs go to stderr; stdout carries MCP messages only.

## Current foundation

Lumislice already has the engine boundary needed for this design:

- `lumislice-workflow::scene::Scene` owns models, selection, transforms, support contacts, and undo/redo.
- `lumislice-workflow::project` loads and atomically saves versioned `.lmsproj` archives.
- `lumislice-workflow::engine` exposes import, analysis, repair, thickness, hollowing, directed drains, supports, slicing, mesh export, and native export.
- `lumislice-workflow::headless` proves that GUI and standalone CLI can share a pipeline, but it currently builds a scene, runs once, and exits.
- `lumislice-workflow::{calibration,custom_printer,custom_resin,network}` provide calibration, persistent profiles, discovery, upload, and status.
- `lumislice-gui/src/tools.rs` has a central `Command` enum, while `app.rs` adds operations not represented there. The agent implementation should complete and reuse this command registry rather than simulate mouse input.
- `lumislice-gen` and `lumislice-gen-protocol` already define supervised generation jobs, events, cancellation, and artifact validation.

The `lumislice-control` crate now implements versioned command/result DTOs, validation, headless session state, revisions, and request-ID idempotency. `lumislice mcp --backend headless [--project path]` provides the MCP stdio transport with 39 discoverable tools covering the Phase 0–1 project/model/settings/support/slice/estimate/export workflow. Operations are synchronous in this increment. GUI IPC, full generation/device/layer coverage, confirmation mediation, and release hardening remain in Phases 2–4 below; `session.capabilities` reports these as unavailable instead of advertising placeholder tools.

## Architecture

```text
AI agent / MCP client
        │
        │ MCP, JSON-RPC over stdio
        ▼
lumislice mcp
        │
        ├── headless backend (default)
        │     Stateful project session
        │     Scene + print profile + current job + undo + operations
        │     Direct calls into lumislice-workflow and engine crates
        │
        └── GUI backend
              Local IPC: Unix socket or Windows named pipe
                    │
                    ▼
              Running lumislice-gui
              Command queue → UI thread → existing commands/workers
              State events + app-window screenshots → MCP client
```

One MCP process owns one control session. A session is either headless or attached to one GUI instance. This gives clear undo history, confirmation ownership, operation cancellation, and revision semantics. Run another `lumislice mcp` process for another independent session.

Proposed invocation:

```sh
# Empty in-memory project; no project file is written until project.save.
lumislice mcp

# Open a project in a stateful headless session.
lumislice mcp --backend headless --project /path/to/scene.lmsproj

# Attach to the current user's running GUI through its default local endpoint.
lumislice mcp --backend gui

# Explicit endpoint, useful when several GUI instances are open.
lumislice mcp --backend gui --endpoint /path/to/lumislice-gui.sock
```

The GUI exposes IPC only after the user enables **Settings → Agent Control → Allow local control**, or starts it with an explicit `--agent-ipc` option. The enable dialog states whether control is read-only or read/write. The default is read/write with confirmations; a read-only session omits mutating tools from `tools/list`.

## Shared command model

Both backends execute the same validated command envelope:

```json
{
  "protocol_version": 1,
  "command": "model.transform",
  "arguments": {
    "model_id": 7,
    "position_mm": [50.0, 40.0, 0.0]
  },
  "expected_revision": 18,
  "request_id": "client-generated-unique-id"
}
```

Every state mutation returns a monotonically increasing `revision`. A caller can supply `expected_revision`; a mismatch returns `revision_conflict` with the current revision and a state-resource URI. This prevents an agent from silently overwriting a human's newer GUI edits. `request_id` is idempotency-scoped to the session: repeating a completed request returns its original result instead of importing, slicing, exporting, or sending twice.

All commands use millimetres, seconds, degrees, percentages, and stable numeric model/support IDs. Paths are strings at the protocol boundary and are resolved by the backend without evaluating shell syntax. Unknown fields are rejected. Numeric fields reject non-finite values and use the same limits as existing engine/profile validation.

Long operations return an `operation_id` immediately. MCP progress notifications report completed/total units when available. `operation.wait` returns the final structured result, and `operation.cancel` maps to worker cancellation or kills the full generation process tree through the existing generation supervisor. Disconnecting stdio cancels ephemeral work and closes the session; an attached GUI continues running, but agent-started operations are cancelled unless the user chose **Keep running in GUI**.

## Tool surface

Tool names are stable, dot-namespaced, and independent of widget positions. `tools/list` advertises JSON Schemas and annotations such as read-only, destructive, and long-running. `session.capabilities` reports backend, enabled formats, generation backends, network protocols, and optional features so a client does not infer support from a printer name.

| Area | Planned MCP tools | Operations covered |
| --- | --- | --- |
| Session and discovery | `session.info`, `session.capabilities`, `operation.status`, `operation.wait`, `operation.cancel`, `events.read` | Backend state, supported operations, progress, completion, cancellation, ordered event catch-up |
| Project | `project.new`, `project.open`, `project.save`, `project.save_as`, `project.close`, `project.get_state`, `project.undo`, `project.redo` | New/open/save/close, dirty state, selection, settings snapshot, history |
| Models and scene | `model.import`, `model.list`, `model.select`, `model.duplicate`, `model.delete`, `model.transform`, `model.mirror`, `model.rotate_90`, `model.lay_on_plate`, `model.auto_orient`, `model.fit_to_plate`, `model.export`, `scene.arrange`, `scene.bounds` | STL/OBJ/3MF/GLB import, all current transforms, layout, bounds feedback, prepared STL/OBJ/3MF export |
| Analysis and mesh preparation | `mesh.analyze`, `mesh.repair`, `mesh.prepare`, `mesh.thickness`, `mesh.hollow`, `mesh.auto_drain`, `mesh.add_drain`, `mesh.clear_analysis` | Repair and reports, thickness markers, hollowing/infill, automatic and arbitrary directed drains, suction/cavity checks |
| Supports | `supports.auto`, `supports.list`, `supports.add`, `supports.move`, `supports.delete`, `supports.clear`, `supports.get_settings`, `supports.set_settings` | Light/Medium/Heavy auto supports, manual add/move/delete, branches/trees/pillars, crosslinks, preservation of manual contacts |
| Print configuration | `settings.get`, `settings.update`, `settings.reset`, `printer.list`, `printer.get`, `printer.select`, `printer.import_from_file`, `printer.save_custom`, `resin.list`, `resin.select`, `resin.save_custom`, `resin.delete_custom` | Every current exposure/motion/AA/compensation/PWM/layer setting, printer/resin databases, custom profiles and sliced-file machine import |
| Slice, estimates, export | `job.slice`, `job.get_state`, `job.estimate`, `job.export`, `job.inspect_file`, `calibration.generate` | Active/all-model slicing, current `PrintJob`, time/resin/cost estimates, all registered native writers, sliced-file inspection, exposure tests |
| Layers | `layer.list`, `layer.get`, `layer.render`, `layer.get_params`, `layer.set_params`, `layer.analyze`, `layer.list_issues`, `layer.edit`, `layer.import_png`, `layer.export_png` | Decoded pixels and metadata, exposure/PWM edits, planned issue analysis and pixel editing, PNG round-trip |
| Generation | `generation.from_photo`, `generation.from_text`, `generation.status`, `generation.cancel`, `generation.retry`, `generation.list_models`, `generation.download_model`, `generation.insert_artifact` | Existing mock/real sidecar orchestration, model management, preparation, cancellation/retry, one undoable scene insertion |
| Printer connection | `printer.discover`, `printer.network_status`, `printer.send` | Declared UDP discovery and HTTP JSON v1 status/upload; sending always requires fresh confirmation |
| Live GUI | `gui.get_state`, `gui.screenshot`, `gui.set_tab`, `gui.set_view`, `gui.set_camera`, `gui.focus_model`, `gui.focus_layer`, `gui.show_notification` | Prepare/Preview/Print selection, camera and layer focus, application-only image capture, visible agent activity |

`layer.analyze`, `layer.list_issues`, `layer.edit`, and PNG tools become available when the corresponding Preview features land. The tool registry must be generated from implemented operations: a schema test fails if a GUI `Command`, public CLI operation, or workflow capability is added without an MCP mapping or an explicit `internal-only` reason.

### Common result shape

Mutating and asynchronous tools return structured content with a compact text JSON copy for clients that do not consume `structuredContent`:

```json
{
  "ok": true,
  "revision": 19,
  "operation_id": null,
  "result": {
    "model_id": 7,
    "bounds_mm": {
      "min": [40.0, 30.0, 0.0],
      "max": [60.0, 50.0, 20.0]
    }
  },
  "state_uri": "lumislice://session/state"
}
```

Domain failures return `isError: true` with a machine-readable code, readable message, current revision, and optional details. Unknown tools and malformed JSON Schema arguments remain JSON-RPC protocol errors. Errors never include generation prompts, profile file contents, or printer payloads.

## Example JSON Schemas

These are representative schemas for `tools/list`; shared definitions can be deduplicated in the implementation. Each tool also has an `outputSchema` generated from its result DTO.

### Import a model

```json
{
  "name": "model.import",
  "title": "Import model",
  "description": "Import an STL, OBJ, 3MF, or GLB file into the current scene.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "path": { "type": "string", "minLength": 1 },
      "auto_orient": { "type": "boolean", "default": false },
      "lay_flat": { "type": "boolean", "default": false },
      "expected_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["path"]
  }
}
```

### Transform a model

```json
{
  "name": "model.transform",
  "title": "Transform model",
  "description": "Set any subset of the model's absolute scene transform; omitted fields retain their values.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "model_id": { "type": "integer", "minimum": 1 },
      "position_mm": {
        "type": "array",
        "items": { "type": "number" },
        "minItems": 3,
        "maxItems": 3
      },
      "rotation_deg": {
        "type": "array",
        "items": { "type": "number" },
        "minItems": 3,
        "maxItems": 3
      },
      "scale_percent_xyz": {
        "type": "array",
        "items": { "type": "number", "exclusiveMinimum": 0 },
        "minItems": 3,
        "maxItems": 3
      },
      "expected_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["model_id"]
  }
}
```

Mirroring remains `model.mirror`, so a negative scale is not needed in the agent schema even though the internal transform supports it.

### Hollow and drain

```json
{
  "name": "mesh.hollow",
  "title": "Hollow model",
  "description": "Hollow a model with optional lattice infill and automatic lowest-point drains.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "model_id": { "type": "integer", "minimum": 1 },
      "wall_thickness_mm": { "type": "number", "exclusiveMinimum": 0 },
      "infill_density_percent": { "type": "number", "minimum": 0, "maximum": 100, "default": 30 },
      "drain": { "type": "boolean", "default": true },
      "drain_diameter_mm": { "type": "number", "exclusiveMinimum": 0, "default": 5 },
      "expected_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["model_id", "wall_thickness_mm"]
  }
}
```

`mesh.add_drain` separately accepts `center_mm`, `direction_xyz`, `diameter_mm`, and `length_mm`, matching the current arbitrary-drain GUI operation.

### Generate supports

```json
{
  "name": "supports.auto",
  "title": "Generate automatic supports",
  "description": "Regenerate automatic contacts while preserving manual supports.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "model_id": { "type": "integer", "minimum": 1 },
      "level": { "type": "string", "enum": ["light", "medium", "heavy"] },
      "structure": { "type": "string", "enum": ["pillars", "branches", "tree"], "default": "pillars" },
      "crosslinks": { "type": "boolean", "default": false },
      "spacing_mm": { "type": "number", "exclusiveMinimum": 0 },
      "expected_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["model_id", "level"]
  }
}
```

### Slice and export

```json
{
  "name": "job.slice",
  "title": "Slice project",
  "description": "Start slicing the active model or all models with the current printer, resin, and print settings.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "scope": { "type": "string", "enum": ["active", "all"], "default": "all" },
      "expected_revision": { "type": "integer", "minimum": 0 }
    }
  }
}
```

```json
{
  "name": "job.export",
  "title": "Export sliced job",
  "description": "Write the current job in a registered native format. Existing files require overwrite confirmation.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "path": { "type": "string", "minLength": 1 },
      "format": { "type": "string", "enum": ["ctb", "ctb-encrypted", "cbddlp", "pm4u", "pm7", "pm7m", "pwsz", "pp1", "pp1m"] },
      "overwrite": { "type": "boolean", "default": false },
      "confirmation_token": { "type": "string", "minLength": 16 },
      "expected_job_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["path"]
  }
}
```

### Edit layer pixels

```json
{
  "name": "layer.edit",
  "title": "Edit layer pixels",
  "description": "Apply an undoable additive or subtractive polyline stroke to an inclusive layer range.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "from_layer": { "type": "integer", "minimum": 1 },
      "to_layer": { "type": "integer", "minimum": 1 },
      "operation": { "type": "string", "enum": ["add", "subtract", "replace"] },
      "gray": { "type": "integer", "minimum": 0, "maximum": 255, "default": 255 },
      "radius_px": { "type": "integer", "minimum": 0, "maximum": 256 },
      "points_xy_px": {
        "type": "array",
        "minItems": 1,
        "maxItems": 1024,
        "items": {
          "type": "array",
          "items": { "type": "integer", "minimum": 0 },
          "minItems": 2,
          "maxItems": 2
        }
      },
      "expected_job_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["from_layer", "to_layer", "operation", "radius_px", "points_xy_px"]
  }
}
```

### Send to a printer

```json
{
  "name": "printer.send",
  "title": "Upload job to printer",
  "description": "Upload an existing exported file to a declared compatible printer. A fresh user confirmation is mandatory.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "printer_id": { "type": "string", "minLength": 1 },
      "address": { "type": "string", "minLength": 1 },
      "port": { "type": "integer", "minimum": 1, "maximum": 65535 },
      "path": { "type": "string", "minLength": 1 },
      "expected_sha256": { "type": "string", "pattern": "^[0-9a-f]{64}$" },
      "confirmation_token": { "type": "string", "minLength": 16 }
    },
    "required": ["printer_id", "address", "port", "path", "expected_sha256", "confirmation_token"]
  }
}
```

The confirmation challenge contains the same hash, canonical destination, file name, and byte count. A file or destination change invalidates it.

### Generate from text

```json
{
  "name": "generation.from_text",
  "title": "Generate model from text",
  "description": "Start the configured local text-to-model pipeline and insert its validated prepared artifact as one undoable model.",
  "inputSchema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "prompt": { "type": "string", "minLength": 1, "maxLength": 4000 },
      "seed": { "type": "integer", "minimum": 0 },
      "backend": { "type": "string", "enum": ["configured", "mock"], "default": "configured" },
      "prepare": {
        "type": "object",
        "additionalProperties": false,
        "properties": {
          "target_height_mm": { "type": "number", "exclusiveMinimum": 0 },
          "hollow": { "type": "boolean", "default": false },
          "wall_thickness_mm": { "type": "number", "exclusiveMinimum": 0 },
          "drain": { "type": "boolean", "default": true }
        }
      },
      "expected_revision": { "type": "integer", "minimum": 0 }
    },
    "required": ["prompt"]
  }
}
```

`generation.from_photo` uses a local `path` plus preparation options. Real backend availability and required local model/runtime revisions come from `session.capabilities`; the server never invents a backend.

## Headless backend

The default backend owns a `HeadlessSession`:

```text
Scene
Printer + ProjectPrintProfile
Hollowing/support options
Current PrintJob + layer edit history + estimates
Project path + dirty flag
Undo/redo history
Operation registry
Revision + request-ID cache
```

Import and cheap state queries execute synchronously. Repair, hollowing, support generation, slicing, calibration, generation, and large exports run on supervised workers. A session mutex serializes commands; workers receive immutable mesh/settings snapshots and publish results only if their starting revision is still current. Otherwise the result is discarded with `revision_conflict`, preventing a completed old slice from replacing a newer scene.

`project.save` uses the existing atomic `.lmsproj` writer. Agent native export should use the same temporary-file-plus-rename pattern rather than exposing partially written output. A headless session never attaches to a GUI's in-memory scene; opening the same `.lmsproj` in two independent sessions is subject to normal revision/existing-file checks at save time.

## Running-GUI backend and live observation

The GUI backend connects `lumislice mcp` to a running application using a versioned JSON-lines IPC protocol with the same command envelope. It is a separate transport from MCP: the agent still sees stdio MCP only.

- **Linux/macOS:** a Unix domain socket under the user's runtime directory, mode `0600`, with same-UID peer-credential verification.
- **Windows:** a named pipe restricted to the current user's SID, with client impersonation/identity validation.
- A per-instance random session identifier and protocol version are exchanged during handshake. No TCP listener, HTTP endpoint, LAN discovery, or remote bind is created for agent control.
- Request size, event queue, screenshot size, and concurrent operation counts are bounded. Slow clients receive a `gap` event and re-fetch state instead of growing memory without limit.

Commands enter the `egui` event loop and call the same command methods as buttons/shortcuts. They do not inject OS input events. Read queries use immutable snapshots. Agent-originated edits enter normal undo history and are labeled in the GUI status bar. A human edit increments the same revision and emits an event immediately.

Live observation uses:

- `lumislice://session/state` for selected tab/model/layer, printer/resin, dirty state, bounds, operation state, and revision.
- `lumislice://session/events` with standard MCP resource subscription/update notifications; `events.read(after_sequence)` retrieves ordered payloads and supports catch-up.
- `gui.screenshot` for an image result containing the Lumislice application window only. Capture uses the render surface or eframe screenshot path, includes active dialogs when requested, and returns the state revision with the PNG. It does not capture the desktop or other windows.
- `gui.focus_model` and `gui.focus_layer` to make the agent's current subject visible before a screenshot. These are view changes, not project edits.

Event examples include `model_added`, `selection_changed`, `transform_changed`, `settings_changed`, `slice_progress`, `slice_finished`, `layer_changed`, `printer_status`, `generation_progress`, `confirmation_requested`, and `confirmation_resolved`. Events carry IDs and numeric measurements, not prompt text or file bytes.

## Safety and confirmations

The server validates every input, uses no shell execution tool, and exposes only structured slicer operations. Local IPC is same-user only. Printer discovery/status are read-only network operations; upload is always confirmed.

Confirmation policy:

| Action | Requirement |
| --- | --- |
| Read state, inspect, analyze, estimate, screenshot | No confirmation; GUI capture is limited to the application window and agent control is visibly enabled |
| Normal in-memory scene edits | No per-edit confirmation; show activity, revision, and undo in the GUI |
| Save over an existing project, export over an existing file, replace a custom profile | Require `overwrite: true` and a fresh single-use confirmation token bound to canonical path, expected existing-file identity, and new-content hash when available |
| Delete a custom profile, close/discard a dirty project | Require a fresh confirmation naming the exact object/project |
| `printer.send` | Always require a fresh confirmation, even when the remote file does not exist; display printer/address, file name, bytes, SHA-256, and layer count |
| Model/runtime download or other externally supplied artifact installation | Require confirmation listing source, destination, and expected digest when known |
| Start/pause/cancel physical printing, if added later | Separate tools and separate fresh confirmations; upload permission never implies start permission |

The first call that needs approval returns `confirmation_required` with a `confirmation_id`, expiry, and human-readable action summary. Approval is a user interaction, not a model argument:

1. In the GUI backend, Lumislice shows a native modal. The user accepts or denies it there. The model cannot approve its own request through an MCP tool.
2. In the headless backend, the MCP client is the user-interaction boundary. It displays the action and sends a dedicated JSON-RPC `lumislice/confirm` message only after an explicit user response. This method is deliberately absent from `tools/list` and from model-callable tools.
3. A successful approval yields a short-lived, single-use token bound to the action digest. The original operation is retried with that token. Expired, reused, or mismatched tokens fail without side effects.

All requests, confirmations, results, and failures go to a bounded audit log with request ID, operation, target ID/path, revision, and outcome. Generation prompts, secrets, printer payloads, and image data are excluded. The GUI keeps a visible **Agent active** indicator and a **Disconnect agent** action.

## CLI parity

“CLI command today” refers to the standalone `lumislice` command unless `lumislice-gui` is named. Examples abbreviate required machine geometry or `--printer` options as `<machine options>`; **missing** means there is no usable command for that operation today, even if an internal workflow API exists.

| Operation | CLI command today | Planned MCP tool | GUI location today / planned tab |
| --- | --- | --- | --- |
| New project | missing | `project.new` | File menu / global File |
| Open project | `.lmsproj` can be a slicing input; no project-only open command | `project.open` | File → Open Project / global File |
| Save project / Save As | missing | `project.save`, `project.save_as` | File menu / global File |
| Import model | `lumislice model.stl out.ctb <machine options>` imports and slices in one run | `model.import` | Models → Add Model / **Prepare** |
| Open sliced file for inspection | `lumislice-gui --inspect job.ctb` prints a summary | `job.inspect_file` | Add Model with sliced file / **Preview** |
| List/select printer | `lumislice --list-printers [vendor]`; `--printer <id>` selects | `printer.list`, `printer.select` | Printer combo / **Prepare**, device status in **Print** |
| Import printer from sliced file | `lumislice model.stl out.ctb --printer-file existing.ctb` | `printer.import_from_file` | No equivalent direct GUI dialog beyond profile selection / **Prepare → Advanced** |
| Create custom printer | missing | `printer.save_custom` | Custom Printer dialog / **Prepare → Printer** |
| List/select resin | `--resin <id>` selects; no list-resins command | `resin.list`, `resin.select` | Resin profile controls / **Prepare** |
| Save/delete custom resin | missing | `resin.save_custom`, `resin.delete_custom` | Custom resin editor / **Prepare → Resin** |
| Numeric move/rotate/scale/mirror | missing | `model.transform`, `model.mirror`, `model.rotate_90` | Exact Values and gizmos / **Prepare** |
| Lay on plate | `lumislice-gui --open model.stl --lay-flat --slice ...` | `model.lay_on_plate` | Drop on Plate / **Prepare** |
| Automatic orientation | `lumislice-gui --open model.stl --auto-orient --slice ...` | `model.auto_orient` | Models → Auto Orientation / **Prepare** |
| Fit to plate | missing | `model.fit_to_plate` | Fit to Platform / **Prepare** |
| Duplicate/delete/select model | missing | `model.duplicate`, `model.delete`, `model.select` | Models list / **Prepare** |
| Automatic arrange | missing | `scene.arrange` | Transformations → Arrange / **Prepare** |
| Build-volume bounds | enforced during any slicing run | `scene.bounds` | Viewport and Slice / **Prepare** |
| Undo/redo | missing | `project.undo`, `project.redo` | Edit menu and toolbar / global |
| Mesh analysis/repair | missing | `mesh.analyze`, `mesh.repair`, `mesh.prepare` | Preparation → Analyze/Repair / **Prepare** |
| Wall-thickness inspection | missing | `mesh.thickness` | Preparation → Wall Thickness / **Prepare** |
| Hollow + lattice + automatic drains | `lumislice model.stl out.ctb --hollow --wall-thickness 2 --drain-hole-diameter 5 --infill-density 30 <machine options>` | `mesh.hollow`, `mesh.auto_drain` | Hollow / **Prepare → Hollow & Drain** |
| Manual arbitrary drain | missing | `mesh.add_drain` | Hollow → Directed Drain / **Prepare** |
| Automatic supports | `lumislice model.stl out.ctb --supports medium --support-structure tree --crosslinks <machine options>` | `supports.auto`, `supports.set_settings` | Supports / **Prepare** |
| Manual support add/move/delete/clear | missing | `supports.add`, `supports.move`, `supports.delete`, `supports.clear`, `supports.list` | Manual Supports / **Prepare** |
| Print settings | `--layer-height`, `--exposure`, `--bottom-exposure`, motion/rest, PWM, AA/blur, XY/morphology flags | `settings.get`, `settings.update`, `settings.reset` | Print Settings / **Prepare** |
| Variable layer height | `--variable-layer <n:mm>` | `settings.update` | Layer Changes / **Prepare → Advanced** |
| Per-layer exposure/PWM | `--layer-exposure <n:s>`, `--layer-pwm <n:1-255>` | `layer.set_params` | Layer Changes / **Prepare → Advanced**, review in **Preview** |
| Slice without immediate native export | GUI headless requires `--slice` but export is optional | `job.slice`, `job.get_state` | Slice / **Prepare → Slice** |
| Estimates | missing; internal `PrintEstimate` is used by GUI | `job.estimate` | Estimate panel / **Preview** |
| Native export | `lumislice model.stl out.ctb --format ctb <machine options>` and other registered formats | `job.export` | Slice → Export / **Preview** |
| Save prepared mesh | missing | `model.export` | Save Model As / **Prepare** |
| Layer list/render/pixel inspection | `--inspect` reports format and layer count only | `layer.list`, `layer.get`, `layer.render` | Layer Preview / **Preview** |
| Per-layer issue analysis | missing | `layer.analyze`, `layer.list_issues` | missing / **Preview → Issues** |
| Layer pixel edit and PNG round-trip | missing | `layer.edit`, `layer.import_png`, `layer.export_png` | missing / **Preview → Edit Layer** |
| Exposure calibration generator | missing | `calibration.generate` | Exposure Calibration / **Print** |
| Generate from photo/text | missing | `generation.from_photo`, `generation.from_text` | Create Model / **Prepare** |
| Generation status/cancel/retry/model management | missing | `generation.status`, `generation.cancel`, `generation.retry`, `generation.list_models`, `generation.download_model`, `generation.insert_artifact` | Generation dialog / **Prepare** |
| Network discovery/status | missing | `printer.discover`, `printer.network_status` | Network Printing / **Print** |
| Upload to printer | missing | `printer.send` | Network Printing / **Print**, confirmed |
| GUI screenshot/state events/camera focus | missing | `gui.screenshot`, `events.read`, `gui.get_state`, `gui.set_view`, `gui.set_camera`, `gui.focus_model`, `gui.focus_layer` | missing / live-agent overlay |
| MCP server | `lumislice mcp --backend headless [--project path]` | `lumislice mcp` hosts the implemented headless tools | Settings → Agent Control remains a Phase 3 GUI IPC item |

## Phased implementation and acceptance checks

### Phase 0 — Command contract and registry (**S**) — implemented for the headless command inventory

Complete the GUI `Command` inventory, define versioned DTOs and JSON Schemas, add revisions/request IDs, and map every CLI/GUI operation to a command. Choose the MCP implementation during this phase; keep its types out of workflow/engine APIs.

Acceptance checks:

- Schema snapshots cover every existing `Command`, headless option group, and table row above.
- Menus, shortcuts, command palette, and IPC dispatch resolve the same command IDs.
- Invalid ranges, unknown fields, bad IDs, and stale revisions fail before mutation.
- `tools/list` output is stable and stdout contains JSON-RPC messages only.

### Phase 1 — Stateful headless MCP (**M**) — synchronous core implemented; supervised worker progress/cancellation remains

Implement `lumislice mcp`, stdio lifecycle, the default headless session, model/project/transform/settings/support/slice/estimate/export tools, operation progress/cancellation, and atomic output confirmation.

Acceptance checks:

- A real MCP client imports `assets/cube.stl`, selects a small test printer, transforms it, adds supports, slices, estimates, exports CTB, saves, and reopens the project.
- Layer pixels, Z values, and layer parameters match an equivalent `workflow::headless` run; timestamps need not make container bytes identical.
- Undo/redo and revision conflicts behave identically across sequential and concurrent calls.
- Cancelling a large slice leaves no output file and no partially applied scene result.

### Phase 2 — Complete operation coverage (**L**)

Add repair/thickness, directed drains, full manual supports, custom profiles, machine import, calibration, prepared mesh export, generation/model management, printer discovery/status/send, and Preview issue/pixel/PNG tools. Implement confirmation mediation and native mock-printer/mock-generation end-to-end tests.

Acceptance checks:

- Every parity-table row has a working tool or an explicitly versioned unavailable capability; no tool silently drops a setting.
- Directed drains and manual support edits survive project save/reopen and match GUI geometry.
- Mock photo/text generation emits progress, supports cancel/retry, validates artifacts, and inserts one undoable model.
- A mock HTTP JSON v1 printer receives the exact confirmed bytes; wrong hash, changed destination, denied approval, and timeout send nothing.
- Pixel edits and PNG round-trips preserve resolution, grayscale, layer count, and export metadata.

### Phase 3 — Live GUI IPC (**M**)

Add same-user Unix sockets/named pipes, GUI command dispatch, snapshots, event subscriptions, application screenshots, tab/camera/model/layer focus, visible activity, and disconnect.

Acceptance checks:

- An agent attaches to a running GUI, watches a human edit, re-reads the new revision, performs an undoable transform, slices, and captures Prepare and Preview screenshots showing the same model/job IDs.
- Events are ordered; a deliberately slow client receives a gap and recovers from a fresh snapshot.
- Human and agent edits never overwrite each other silently; GUI workers continue to report progress after an MCP client disconnects only when the user selected that behavior.
- Read-only attach rejects every mutation and omits those tools from discovery.

### Phase 4 — Hardening and release (**M**)

Complete cross-platform identity checks, bounded queues, audit/redaction, timeout/rate limits, schema compatibility tests, crash recovery, packaging, and user documentation.

Acceptance checks:

- Different-UID/SID clients, oversized frames, malformed handshakes, and unapproved endpoints are rejected without project changes.
- Existing-file overwrite and printer send tests prove no side effect before explicit approval; expired, reused, and action-mismatched tokens fail.
- Stdio remains protocol-clean under errors and worker logging; cancellation and client disappearance release workers and resources.
- Automated acceptance runs pass on Linux and Windows, including Unix socket and named-pipe variants, with a soak test covering repeated attach/detach and large-layer jobs.

After Phase 4, adding a GUI/CLI feature includes its control DTO, schema, safety classification, parity row, and end-to-end agent check in the same change.
