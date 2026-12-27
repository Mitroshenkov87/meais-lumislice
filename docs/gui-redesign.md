# GUI redesign audit — 2026-12-16

Baseline: `origin/wip` (`ec1a1a7`). The wave 7 changes below close every remaining item found by the audit.

## Already in the baseline

- [x] Top-level **Подготовка / Предпросмотр / Печать** tabs and workspace-specific tools (`crates/lumislice-gui/src/tools.rs:4`).
- [x] Reference slicer tool names and prepare → slice/export/print flow (`crates/lumislice-gui/src/app.rs:3750`).
- [x] Custom-drawn workspace and tool icons (`crates/lumislice-gui/src/icons.rs:4`).
- [x] Advanced settings under **Дополнительно / Advanced**, closed by default (`crates/lumislice-gui/src/layout.rs:60`).
- [x] `Ctrl+Space` command palette, `?` shortcut map and guarded single-key input (`crates/lumislice-gui/src/app.rs:1626`).
- [x] Dark Charcoal (`#0E0E10`) and MEAIS Lumislice title/about (`crates/lumislice-gui/src/theme.rs:3`, `crates/lumislice-gui/src/app.rs:8185`).

## Completed in wave 7

- [x] Blender hotkeys: `G` move, `R` rotate, `S` scale, `X/Delete` delete, `H` hide, `Alt+H` unhide, `A` select all, `1/3/7` views, `F` frame selection and `Tab`/`Shift+Tab` tool-panel switching (`crates/lumislice-gui/src/tools.rs:239`, `crates/lumislice-gui/src/app.rs:1626`).
- [x] Conflicts resolved: auto-arrange uses `Shift+A`, hollow uses `Ctrl+H`, fit-to-plate has no single-key shortcut, and frame-selection owns `F` (`crates/lumislice-gui/src/tools.rs:202`).
- [x] All single-key commands are blocked while text has focus; global `Ctrl` commands and `Ctrl+Space` remain available. Routing tests cover both cases (`crates/lumislice-gui/src/tools.rs:478`).
- [x] Every palette command has localized metadata and a displayed shortcut; the full result list scrolls instead of stopping at eight entries (`crates/lumislice-gui/src/tools.rs:90`, `crates/lumislice-gui/src/app.rs:8080`).
- [x] Hide/select/view/frame commands execute real scene and camera operations. Hidden models are excluded from rendering, picking and slicing, and their visibility is saved in projects (`crates/lumislice-workflow/src/scene.rs:307`, `crates/lumislice-workflow/src/project.rs:175`, `crates/lumislice-gui/src/viewport.rs:1601`).
- [x] Toolbar buttons/icons are larger, settings sections have card backgrounds, and Prepare shows the models → orient → supports → hollow → slice → export/print hint (`crates/lumislice-gui/src/layout.rs:6`, `crates/lumislice-gui/src/layout.rs:118`, `crates/lumislice-gui/src/app.rs:3459`).
- [x] Every collapsible section persists its state, with egui click and preferences round-trip tests (`crates/lumislice-gui/src/layout.rs:105`, `crates/lumislice-gui/src/recent.rs:242`).
- [x] RU/EN completeness tests cover all new strings (`crates/lumislice-gui/src/i18n.rs:2369`).
- [x] Three RU before/after pairs are registered in `/workspace/bots/lumislice/shots-m9/manifest.tsv`: `prepare`, `palette`, `shortcuts`.

## Wave 8 independent review

Reviewed 2026-12-17 against the owner spec, using code inspection and live Xvfb runs with `test-models/scorpion-glam/scorpion-glam.stl`. The wave 7 checklist was treated as a claim, not as evidence.

| Spec item | Verdict | Evidence file:line | Fix commit |
|---|---|---|---|
| Prepare / Preview / Print top tabs, large icons, titled setting cards | PASS | `crates/lumislice-gui/src/tools.rs:14`, `crates/lumislice-gui/src/app.rs:2800`, `crates/lumislice-gui/src/layout.rs:11`, `crates/lumislice-gui/src/layout.rs:118` | — |
| Familiar slicer names and models → orient → supports → hollow → slice → export/print order | PASS | `crates/lumislice-gui/src/i18n.rs:1280`, `crates/lumislice-gui/src/app.rs:3479`, `crates/lumislice-gui/src/tools.rs:376` | — |
| Blender G/R/S, X/Delete, H, Alt+H, A, 1/3/7, F and Tab operations | PASS | `crates/lumislice-gui/src/tools.rs:282`, `crates/lumislice-gui/src/app.rs:1538`, `crates/lumislice-gui/src/tools.rs:465` | — |
| Ctrl shortcuts and `?` command search/shortcut map | FIXED: native Linux Ctrl events set `command=true`, which exact modifier matching rejected; `Questionmark+Shift` was also unmatched | `crates/lumislice-gui/src/tools.rs:254`, `crates/lumislice-gui/src/tools.rs:283`, regression test `crates/lumislice-gui/src/tools.rs:504`; live `ru-w8-palette-1280.png` and `ru-w8-shortcuts-1280.png` | `607e274` |
| Palette and shortcut map list every inventory command with a shortcut field | FIXED: unassigned shortcuts rendered as blank cells and the shortcut map repeated three indistinguishable 90° rotation labels | `crates/lumislice-gui/src/tools.rs:91`, `crates/lumislice-gui/src/tools.rs:238`, `crates/lumislice-gui/src/app.rs:3259`, `crates/lumislice-gui/src/app.rs:8123`, `crates/lumislice-gui/src/app.rs:8191` | `607e274` |
| Single-key commands are guarded while text has focus; global Ctrl commands remain available | PASS | `crates/lumislice-gui/src/tools.rs:278`, `crates/lumislice-gui/src/app.rs:1696`, `crates/lumislice-gui/src/tools.rs:541` | — |
| Collapsible panels remember their state | PASS: preferences round-trip and live restart restored Advanced and Transform open | `crates/lumislice-gui/src/layout.rs:53`, `crates/lumislice-gui/src/layout.rs:109`, `crates/lumislice-gui/src/recent.rs:137`, `crates/lumislice-gui/src/app.rs:3426`; `ru-w8-advanced-1280.png` | — |
| Advanced options collapsed by default; beginner view simple | PASS | `crates/lumislice-gui/src/layout.rs:64`, `crates/lumislice-gui/src/app.rs:3499`; `ru-w8-prepare-1280.png` | — |
| RU wording and no clipped/overlapping reviewed layout at 1280×720 and 1920×1080 | PASS | `crates/lumislice-gui/src/i18n.rs:1174`, `crates/lumislice-gui/src/i18n.rs:2419`; `ru-w8-prepare-1280.png`, `ru-w8-prepare-1920.png`, `ru-w8-palette-1280.png`, `ru-w8-shortcuts-1280.png` | — |
| Dark Charcoal remains very dark; MEAIS Lumislice in title/about | PASS | `crates/lumislice-gui/src/theme.rs:3`, `crates/lumislice-gui/src/i18n.rs:2468`, `crates/lumislice-gui/src/app.rs:1247`, `crates/lumislice-gui/src/app.rs:8231` | — |
| Screenshot harness uses the required scorpion model | FIXED: wave 7 script still defaulted to `assets/cube.stl` | `scripts/shots-m9.sh:10` | `607e274` |

Live screenshots are in `/workspace/bots/lumislice/shots-m9/` and registered in its `manifest.tsv`. The focused routing test run passed 16 tests, including `native_linux_ctrl_and_questionmark_events_route_correctly`.

## Wave 9 gap closure

Baseline: `origin/wip` `9e62949`, captured before edits. The final audit also includes the agent-control panel merged from `origin/wip` `d7322d5`. No wave-8 finding remains open.

| Spec item | Status | Evidence file:line |
|---|---|---|
| Bambu Studio / OrcaSlicer-style Prepare / Preview / Print tabs and large tool icons | PASS | `crates/lumislice-gui/src/app.rs:2940`, `crates/lumislice-gui/src/layout.rs:11`, `crates/lumislice-gui/src/tools.rs:504` |
| Settings presented as titled cards | CLOSED: added visible card boundaries using the existing Dark Charcoal palette | `crates/lumislice-gui/src/layout.rs:133`, `crates/lumislice-gui/src/layout.rs:148`; `ru-after-w9-prepare.png`, `ru-after-w9-advanced.png` |
| Familiar slicer models → orient → supports → hollow → slice → export/print workflow | PASS | `crates/lumislice-gui/src/app.rs:3651`, `crates/lumislice-gui/src/tools.rs:424` |
| Blender hotkeys, shortcut map and editable bindings | PASS | `crates/lumislice-gui/src/shortcuts.rs:414`, `crates/lumislice-gui/src/shortcuts.rs:531`, `crates/lumislice-gui/src/shortcuts.rs:580`, `crates/lumislice-gui/src/app.rs:9008` |
| Command search with complete localized labels, hints and displayed shortcuts | CLOSED: added focused search, axis-aware matching, highlighted selection, ArrowUp/ArrowDown wrapping and Enter execution | `crates/lumislice-gui/src/app.rs:8903`, `crates/lumislice-gui/src/tools.rs:289`, `crates/lumislice-gui/src/tools.rs:296`, tests `crates/lumislice-gui/src/tools.rs:638`, `crates/lumislice-gui/src/tools.rs:658`; `ru-after-w9-palette.png` |
| Collapsible panels with persistent state | CLOSED: the models sidebar now joins the settings panel and sections; collapse survives restart | `crates/lumislice-gui/src/layout.rs:31`, `crates/lumislice-gui/src/layout.rs:66`, `crates/lumislice-gui/src/app.rs:3549`, `crates/lumislice-gui/src/recent.rs:105`, tests `crates/lumislice-gui/src/layout.rs:327`, `crates/lumislice-gui/src/recent.rs:258` |
| Advanced options under Дополнительно / Advanced, closed by default | PASS | `crates/lumislice-gui/src/layout.rs:74`, `crates/lumislice-gui/src/app.rs:3651`; `ru-after-w9-advanced.png` |
| Readable RU/EN layouts at 1280×800 and 1920×1080, with complete translations | PASS | `crates/lumislice-gui/src/layout.rs:349`, `crates/lumislice-gui/src/i18n.rs:2439`, `crates/lumislice-gui/src/i18n.rs:2455`; `ru-after-w9-prepare.png`, `ru-after-w9-preview.png`, `ru-after-w9-print.png`, `ru-after-w9-1920-prepare.png` |
| Dark Charcoal and MEAIS Lumislice throughout the shell | PASS | `crates/lumislice-gui/src/theme.rs:3`, `crates/lumislice-gui/src/app.rs:3091`, `crates/lumislice-gui/src/app.rs:9126`, `crates/lumislice-gui/src/i18n.rs:2573` |
| Agent-control panel when present | PASS: absent in the before baseline, merged and captured in the after UI | `crates/lumislice-gui/src/app/agent.rs:462`; `ru-after-w9-agent.png` |
| Wave-8 native Ctrl / `?`, shortcut display and command-label findings | CLOSED: fixes retained alongside editable bindings | `crates/lumislice-gui/src/tools.rs:563`, `crates/lumislice-gui/src/shortcuts.rs:402`, `crates/lumislice-gui/src/shortcuts.rs:531` |
| Required RU before/after evidence and non-destructive manifest handling | CLOSED | `scripts/shots-m9.sh:150`, `scripts/shots-m9.sh:174`, `scripts/shots-m9.sh:257`, `scripts/screenshot-harness.sh:44`; `/workspace/bots/lumislice/shots-m9/manifest.tsv` |

The GUI test run passed 119 unit tests and 4 headless integration tests on the merged tree. Live Xvfb checks exercised all three tabs, palette focus/arrow navigation, the expanded Advanced card, the agent-control panel, and models-panel collapse followed by a restart. All shots use `test-models/scorpion-glam/scorpion-glam.stl`; PNGs remain outside the repository.
