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
