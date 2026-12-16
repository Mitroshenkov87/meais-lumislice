# GUI redesign audit — 2026-12-16

Baseline: `origin/wip` (`ec1a1a7`). The wave 7 changes below close every remaining item found by the audit.

## Already in the baseline

- [x] Top-level **Подготовка / Предпросмотр / Печать** tabs and workspace-specific tools (`crates/lumislice-gui/src/tools.rs:4`).
- [x] CHITUBOX tool names and prepare → slice/export/print flow (`crates/lumislice-gui/src/app.rs:3750`).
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
| CHITUBOX-familiar names and models → orient → supports → hollow → slice → export/print order | PASS | `crates/lumislice-gui/src/i18n.rs:1280`, `crates/lumislice-gui/src/app.rs:3479`, `crates/lumislice-gui/src/tools.rs:376` | — |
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
