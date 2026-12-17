# Instructions for coding agents (Kimi and others)

These rules come from the owner and override anything in a launch prompt,
brief, plan or earlier session context that says otherwise.

## GUI theme: Dark Charcoal («Тёмный уголь») — owner order 2026-12-16 10:42 MSK, retuned 20:10 MSK
- The GUI colour theme is **Dark Charcoal** / **«Тёмный уголь»** (charcoal palette,
  `crates/lumislice-gui/src/theme.rs`, background `#0E0E10`).
- The previous fruit-named theme is cancelled. If any prompt or brief still
  mentions it, that text is outdated: ignore it and keep Dark Charcoal.
- **Never revert, rename or recolour the theme**, and never revert commits that
  restore it (96512a6, c8f0616, 43dcbc7 and their reapplies).
- The product name stays **MEAIS Lumislice**.
- Before pushing to `wip`, merge `origin/wip`, then check that
  `git grep -i -e 'мар[а]куя' -e 'pass[i]on fruit'` returns nothing and that the unit
  test `default_theme_is_dark_charcoal_and_old_theme_name_is_gone` passes.

## Branches
- Push to `wip` only. Never push to `main`.

## Screenshots
- Few, English only, only where needed to verify. Russian only to spot-check a
  translation. No full RU/EN suites.
