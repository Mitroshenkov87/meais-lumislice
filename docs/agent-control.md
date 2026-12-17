# AI-agent control: MCP, CLI and live GUI automation

MEAIS Lumislice exposes structured local control through the Model Context Protocol (MCP), equivalent `lumislice control` commands, and an opt-in running-GUI backend. The control registry contains 90 tools. Headless MCP advertises 82 of them; the 8 `gui.*` tools require a GUI backend. All eight GUI operations are implemented through the existing egui-thread envelope, while discovery of other operations is limited to the GUI's implemented subset. Read-only GUI attachment advertises only read-only tools.

The protocol uses newline-delimited JSON-RPC 2.0 over stdin/stdout with MCP protocol version `2025-06-18`. Logs go to stderr; stdout carries protocol messages only. Tool discovery includes JSON input/output schemas and read-only, destructive, and long-running annotations.

## Start a server

```sh
# Empty in-memory headless project.
lumislice mcp

# Open a project in a stateful headless session.
lumislice mcp --backend headless --project /path/to/scene.lmsproj

# Attach to an explicitly enabled running GUI.
lumislice mcp --backend gui
lumislice mcp --backend gui --endpoint /path/to/lumislice-gui.sock
lumislice mcp --backend gui --read-only
```

Example MCP client configuration for a headless server (adjust the executable and project paths):

```json
{
  "mcpServers": {
    "lumislice": {
      "command": "/usr/local/bin/lumislice",
      "args": [
        "mcp",
        "--backend",
        "headless",
        "--project",
        "/path/to/scene.lmsproj"
      ]
    }
  }
}
```

For live GUI control, replace the `args` array with `["mcp", "--backend", "gui", "--endpoint", "/path/to/lumislice-gui.sock"]`. Omit `--project` and `--endpoint` to use an empty headless session or the default GUI endpoint respectively.

Start the GUI with local control enabled:

```sh
# Default endpoint, read/write control.
lumislice-gui --agent-ipc --open assets/cube.stl

# Explicit endpoint.
lumislice-gui --agent-ipc /tmp/lumislice-agent.sock

# Read-only control.
lumislice-gui --agent-ipc /tmp/lumislice-agent.sock --agent-read-only
```

The default Unix endpoint is `$XDG_RUNTIME_DIR/lumislice/agent.sock`, or the corresponding path under the system temporary directory when `XDG_RUNTIME_DIR` is unset. The default Windows endpoint is `\\.\pipe\lumislice-agent`. Use explicit endpoints for multiple GUI instances.

## Backends

### Headless

`lumislice-control::HeadlessSession` owns the scene, selection, printer/resin, complete print and support settings, current job, project path, dirty state, undo/redo, revisions, request-ID cache, confirmations, operation registry, events, and audit history. It calls the same workflow engine as the CLI and GUI.

Every accepted mutation increments a revision. `expected_revision` rejects stale writes. A session-scoped `request_id` returns the original result for an identical replay and rejects reuse for different arguments. The request cache is bounded to 1,024 entries.

Project saves use the existing atomic `.lmsproj` writer. Native and prepared-mesh exports write unique temporary files and rename them only when the operation succeeds on the session thread. A late result is discarded after cancellation, timeout, or a revision change.

### Running GUI

The GUI backend connects MCP to one running application through the same versioned command envelope. Agent commands are handled on the egui thread and use the existing scene, transform, history, view, and worker methods; no OS input events are injected.

Unix transport has these protections:

- Unix domain socket with mode `0600` and parent directory mode `0700`.
- Same-UID endpoint checks and Linux `SO_PEERCRED` verification.
- Versioned handshake with a per-instance session identifier.
- Maximum 1 MiB requests and 16 MiB responses.
- UI wakeups for every request and a 30-second response timeout.
- Read-only enforcement in both discovery and command dispatch.
- Visible **Agent active** status and **Disconnect agent** action.

The GUI event queue holds 2,048 entries. `events.read` returns ordered events, reports a gap after overflow, and includes a fresh state snapshot for recovery. Agent-started GUI slicing has operation IDs and progress; a canceled completion is ignored. Disconnecting cancels agent-started work without closing the GUI.

`gui.screenshot` uses eframe's application render callback and returns an MCP image plus structured PNG metadata. It captures the Lumislice window only, never the desktop. `gui.focus_model`, `gui.focus_layer`, tab/view selection, and camera control prepare the desired view before capture.

Windows uses byte-mode named pipes behind `cfg(windows)`. The server obtains the current process token's user SID and creates each pipe with an SDDL DACL containing only that SID; the pipe is non-inheritable and single-instance. Clients connect through the standard Windows file API, then use the same versioned handshake, request limits, envelopes, read-only rules, and UI dispatch as Unix. `cargo check --target x86_64-pc-windows-gnu` covers the transport. Physical Windows acceptance and cross-user rejection remain release tasks. Non-Linux Unix targets reject connections when peer credentials are unavailable; other targets return an explicit transport error.

## Supervised operations

Repair, preparation, thickness sampling, hollowing, automatic/directed drains, support generation, slicing, calibration, photo generation, and native/mesh export run on supervised workers.

Long calls return immediately:

```json
{
  "ok": true,
  "revision": 18,
  "operation_id": "op-4",
  "result": { "status": "running" },
  "state_uri": "lumislice://session/state"
}
```

Use `operation.status`, `operation.wait`, and `operation.cancel`. `events.read` provides ordered start/progress/finish events; the server also emits `notifications/progress` and `lumislice/event`. MCP `notifications/cancelled` cancels the operation associated with the original tools/call request ID. `generation.status`, `generation.cancel`, and `generation.retry` provide generation-specific aliases.

Workers have bounded concurrency (8), configurable `timeout_ms` (default 15 minutes, maximum one hour in schemas), panic containment, and cancellation flags. The generation supervisor additionally kills the sidecar process tree when needed. Disconnecting stdio cancels session work. Terminal operations retain their final status and structured result/error.

A successful scene mutation is applied only if its starting revision is still current. Otherwise it finishes with `revision_conflict`. Cancellation and timeout are terminal immediately; late results and temporary files are discarded without changing scene or job state.

## Tool coverage

| Area | Tools |
| --- | --- |
| Session and operations | `session.info`, `session.capabilities`, `operation.status`, `operation.wait`, `operation.cancel`, `events.read`, `audit.read` |
| Project | `project.new`, `project.open`, `project.save`, `project.save_as`, `project.close`, `project.get_state`, `project.undo`, `project.redo` |
| Models and scene | `model.import`, `model.list`, `model.select`, `model.duplicate`, `model.delete`, `model.transform`, `model.mirror`, `model.rotate_90`, `model.lay_on_plate`, `model.auto_orient`, `model.fit_to_plate`, `model.export`, `scene.arrange`, `scene.bounds` |
| Mesh | `mesh.analyze`, `mesh.repair`, `mesh.prepare`, `mesh.thickness`, `mesh.hollow`, `mesh.auto_drain`, `mesh.add_drain`, `mesh.clear_analysis` |
| Supports | `supports.auto`, `supports.list`, `supports.add`, `supports.move`, `supports.delete`, `supports.clear`, `supports.get_settings`, `supports.set_settings` |
| Configuration | `settings.get`, `settings.update`, `settings.reset`, `printer.list`, `printer.get`, `printer.select`, `printer.import_from_file`, `printer.save_custom`, `resin.list`, `resin.select`, `resin.save_custom`, `resin.delete_custom` |
| Slice and export | `job.slice`, `job.get_state`, `job.estimate`, `job.export`, `job.inspect_file`, `calibration.generate` |
| Layers | `layer.list`, `layer.get`, `layer.render`, `layer.get_params`, `layer.set_params`, `layer.analyze`, `layer.list_issues`, `layer.edit`, `layer.import_png`, `layer.export_png` |
| Generation | `generation.from_photo`, `generation.from_text`, `generation.status`, `generation.cancel`, `generation.retry`, `generation.list_models`, `generation.download_model`, `generation.insert_artifact` |
| Printer connection | `printer.discover`, `printer.network_status`, `printer.send` |
| Live GUI | `gui.get_state`, `gui.screenshot`, `gui.set_tab`, `gui.set_view`, `gui.set_camera`, `gui.focus_model`, `gui.focus_layer`, `gui.show_notification` |

Layer numbers in agent arguments are one-based. Pixel strokes support `add`, `subtract`, and `replace`, a grayscale value, a radius up to 256 pixels, and up to 1,024 points. PNG import checks the inclusive range, resolution, and grayscale data before changing the job. PNG export uses atomic writes.

Photo generation uses the installed `lumislice-gen` sidecar and its real protocol, progress, cancellation, crash handling, and artifact verification. `model_path` identifies the local reconstruction model required by that backend. `backend: "mock"` verifies that the installed sidecar is actually the mock backend. `generation.insert_artifact` imports the validated result as one undoable model. Preparation can scale, repair, hollow, and drain the artifact before insertion.

`generation.list_models` reads the cached or bundled signed MDL catalog and the Lumislice application manifest. It returns the catalog revision, model versions, file sizes/hashes, and verified installation state. `generation.download_model` resolves the selected model from the application manifest bundled with this build and binds the request to the loaded signed-catalog revision. It downloads through the existing HTTPS/URL guards, verifies SHA-256, retains resumable partial data, records shared-store references, and materializes the Lumislice model view. It runs as a supervised byte-progress operation and requires a fresh confirmation token bound to model ID, version, catalog hash, byte count, and every file hash. No `lumislice-mdl` naming or storage paths are changed.

One capability is explicitly versioned as unavailable rather than simulated:

- `generation_text_v1_requires_external_pipeline`: the headless text-to-image runner is not installed/exposed. `generation.from_text` returns `capability_unavailable`.

## Safety and confirmations

Structured operations never evaluate shell syntax. Schemas and DTOs reject unknown fields, invalid ranges, bad IDs, and stale revisions. GUI dispatch applies the same unknown-field checks.

Existing project/output files require `overwrite: true` and a fresh confirmation token. Custom-profile replacement, dirty-project discard, and custom-resin deletion also require confirmation. The first call returns `confirmation_required` with `confirmation_id`, expiry, action, and safe target details. The MCP client presents this to the user and calls the dedicated JSON-RPC method:

```json
{
  "jsonrpc": "2.0",
  "id": 20,
  "method": "lumislice/confirm",
  "params": { "confirmation_id": "confirmation-1", "approved": true }
}
```

The response contains a short-lived, single-use `confirmation_token`. Retry the original operation with that token. Expired, reused, mismatched, denied, and changed-target confirmations fail without the requested side effect. This method is not a model-callable tool.

An attached GUI mediates every operation annotated as destructive. The first call returns `confirmation_required` with `approval_method: "gui"` and places the operation in the GUI's bounded **Agent approval required** queue; no mutation runs at this stage. The GUI user must approve or deny it within 60 seconds. After approval, call `lumislice/confirm` to obtain the token, then retry the original operation with that token. Calling it while the queue entry is still pending returns `gui_approval_pending`. The token is bound to the command, exact arguments, GUI revision, and GUI session, and is consumed on use. Disconnecting clears pending approvals. Read-only connections cannot request approval or dispatch mutations.

`printer.send` always requires confirmation. The challenge is bound to printer ID, canonical address/port, file name, byte count, and SHA-256. The file is hashed before connection; a hash mismatch sends nothing. Upload does not grant permission to start or control physical printing.

The bounded audit log records request ID, operation, safe target ID/path, revision, and outcome. Generation prompts, secrets, printer payloads, and image bytes are excluded. `audit.read` retrieves it. MCP requests are limited to 1 MiB and 120 requests per second.

## CLI parity

Every registered MCP tool has an equivalent CLI invocation:

```sh
lumislice control <operation> '<JSON arguments>' [--backend headless|gui] [--project path] [--endpoint path] [--read-only] [--wait-ms n] [--approve] [--json]
```

Examples:

```sh
lumislice control session.info --json
lumislice control printer.list '{"vendor":"Elegoo"}' --json
lumislice control model.import '{"path":"assets/cube.stl","lay_flat":true}'
lumislice control job.slice '{}'
lumislice control project.save_as '{"path":"scene.lmsproj"}'
lumislice control project.save_as '{"path":"existing.lmsproj"}' --approve
lumislice control generation.list_models
lumislice control generation.download_model '{"model_id":"triposg"}' --approve --wait-ms 3600000
lumislice control gui.get_state --backend gui
lumislice control gui.set_tab '{"tab":"preview"}' --backend gui
lumislice control gui.screenshot --backend gui --endpoint /tmp/lumislice-agent.sock
```

CLI and MCP calls share `ControlBackend`, tool specifications, result envelopes, and error DTOs. Headless CLI calls open an optional project; GUI CLI calls attach to the same endpoint and advertised/read-only operation set as MCP. CLI automatically waits for worker completion. `--json` emits one compact result object on stdout; failures exit nonzero and emit a JSON error object on stderr. `--approve` is the user's explicit approval for a returned headless challenge; it adds the resulting token and the required overwrite/discard/confirm flag. For an attached GUI, approve the queued operation in the GUI and then rerun the same command with `--approve`; the CLI cannot click or bypass the GUI approval.

Parity tests compare every registry operation with CLI discovery and actual MCP discovery, verify that attached-GUI discovery includes every `gui.*` tool with identical serialized schemas, and check mappings for legacy slicing, printer listing, MCP hosting, and generic control.

## Verification

The automated suites cover:

- Revision conflicts, unknown fields, request-ID replay/conflicts, and schema completeness.
- Worker progress, cancellation, per-operation timeouts, panic containment, late-result cleanup, and revision conflicts.
- Real MCP import/transform/support/slice/estimate/export/save/reopen.
- Layer pixel edits, issue analysis, PNG round-trips, and job revisions.
- Single-use overwrite confirmation and unchanged output before approval.
- GUI approval pending/approved/denied states, argument/revision binding, single-use tokens, and confirmation forwarding.
- Machine-readable CLI success/error output and exact MCP registry/resource discovery.
- Mock generation progress, cancellation, retry, validated insertion, and undo/redo.
- Same-user GUI handshake and command forwarding.
- Signed-catalog listing, confirmation binding, real verified model download/view installation, and shared references.
- CLI/MCP registry parity and complete attached-GUI `gui.*` schema coverage.
- Windows GNU compile-check for named-pipe client/server transport.

The live Linux acceptance run additionally verified a real GUI attach, transform, undo, fit-to-plate, slicing, ordered events, layer focus, application PNG capture, and read-only reconnect/rejection.
